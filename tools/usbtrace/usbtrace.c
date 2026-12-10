// SPDX-License-Identifier: GPL-2.0-only
// usbtrace: logs every libusb control transfer and bulk OUT transfer a program makes, so the Rust driver's
// USB traffic can be diffed against the C++ reference (devourer / wifi-sdr) without changing upstream code.
//
// macOS: build with tools/usbtrace/build.sh, then
//   USBTRACE_OUT=trace.txt DYLD_INSERT_LIBRARIES=target/usbtrace.dylib upstream/bin/wsdr_probe ...
// (works for programs linked against a libusb dylib that are not hardened-runtime signed).
//
// Line formats (hex, one transfer per line, in call order):
//   W <wValue> <wIndex> <data>            vendor write   (request type 0x40, request 0x05: a register write)
//   R <wValue> <wIndex> <len> <data>      vendor read    (0xc0 / 0x05), with the bytes the device returned
//   C <bmRequestType> <bRequest> <wValue> <wIndex> <len> <rc> <data>   any other control transfer
//   B <ep> <len> <rc> <data>              synchronous bulk OUT (data truncated past USBTRACE_MAX bytes, then a
//                                         64-bit FNV-1a hash of the whole buffer)
//   A <ep> <len> <data>                   asynchronous bulk OUT submitted (same truncation)
//   I <ep> <len>                          asynchronous bulk IN submitted (first 8 only, then a count)

#include <dlfcn.h>
#include <pthread.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

struct libusb_device_handle;
struct libusb_transfer {
  struct libusb_device_handle *dev_handle;
  uint8_t flags;
  unsigned char endpoint;
  unsigned char type;
  unsigned int timeout;
  int status;
  int length;
  int actual_length;
  void *callback;
  void *user_data;
  unsigned char *buffer;
  int num_iso_packets;
};

int libusb_control_transfer(struct libusb_device_handle *h, uint8_t rt, uint8_t rq, uint16_t val, uint16_t idx,
                            unsigned char *data, uint16_t len, unsigned int timeout);
int libusb_bulk_transfer(struct libusb_device_handle *h, unsigned char ep, unsigned char *data, int len,
                         int *transferred, unsigned int timeout);
int libusb_submit_transfer(struct libusb_transfer *t);

static FILE *g_out;
static pthread_mutex_t g_mu = PTHREAD_MUTEX_INITIALIZER;
static int g_max = 64;
static long g_in_count;

static FILE *out(void) {
  if (!g_out) {
    const char *p = getenv("USBTRACE_OUT");
    g_out = p ? fopen(p, "w") : stderr;
    if (!g_out) g_out = stderr;
    const char *m = getenv("USBTRACE_MAX");
    if (m) g_max = atoi(m);
  }
  return g_out;
}

static void hex(FILE *f, const unsigned char *d, int n) {
  if (n <= 0 || !d) {
    fputc('-', f);
    return;
  }
  int shown = n > g_max ? g_max : n;
  for (int i = 0; i < shown; i++) fprintf(f, "%02x", d[i]);
  if (shown < n) {
    uint64_t h = 1469598103934665603ull;
    for (int i = 0; i < n; i++) h = (h ^ d[i]) * 1099511628211ull;
    fprintf(f, "...#%016llx", (unsigned long long)h);
  }
}

static int my_control(struct libusb_device_handle *h, uint8_t rt, uint8_t rq, uint16_t val, uint16_t idx,
                      unsigned char *data, uint16_t len, unsigned int timeout) {
  int rc = libusb_control_transfer(h, rt, rq, val, idx, data, len, timeout);
  pthread_mutex_lock(&g_mu);
  FILE *f = out();
  if (rt == 0x40 && rq == 0x05) {
    fprintf(f, "W %04x %04x ", val, idx);
    hex(f, data, len);
    if (rc != len) fprintf(f, " rc=%d", rc);
  } else if (rt == 0xc0 && rq == 0x05) {
    fprintf(f, "R %04x %04x %d ", val, idx, len);
    hex(f, data, rc > 0 ? rc : 0);
    if (rc != len) fprintf(f, " rc=%d", rc);
  } else {
    fprintf(f, "C %02x %02x %04x %04x %d %d ", rt, rq, val, idx, len, rc);
    hex(f, data, (rt & 0x80) ? (rc > 0 ? rc : 0) : len);
  }
  fputc('\n', f);
  fflush(f);
  pthread_mutex_unlock(&g_mu);
  return rc;
}

static int my_bulk(struct libusb_device_handle *h, unsigned char ep, unsigned char *data, int len, int *transferred,
                   unsigned int timeout) {
  int rc = libusb_bulk_transfer(h, ep, data, len, transferred, timeout);
  if (!(ep & 0x80)) {
    pthread_mutex_lock(&g_mu);
    FILE *f = out();
    fprintf(f, "B %02x %d %d ", ep, len, rc);
    hex(f, data, len);
    fputc('\n', f);
    fflush(f);
    pthread_mutex_unlock(&g_mu);
  }
  return rc;
}

static int my_submit(struct libusb_transfer *t) {
  pthread_mutex_lock(&g_mu);
  FILE *f = out();
  if (!(t->endpoint & 0x80)) {
    fprintf(f, "A %02x %d ", t->endpoint, t->length);
    hex(f, t->buffer, t->length);
    fputc('\n', f);
  } else if (g_in_count++ < 8) {
    fprintf(f, "I %02x %d\n", t->endpoint, t->length);
  }
  fflush(f);
  pthread_mutex_unlock(&g_mu);
  return libusb_submit_transfer(t);
}

__attribute__((destructor)) static void done(void) {
  if (g_out) {
    fprintf(g_out, "# %ld bulk IN transfers submitted\n", g_in_count);
    fflush(g_out);
  }
}

// dyld interposing: calls to the libusb functions from other images come here instead.
#define INTERPOSE(rep, orig)                                                                                  \
  __attribute__((used)) static struct {                                                                       \
    const void *r;                                                                                            \
    const void *o;                                                                                            \
  } interpose_##orig __attribute__((section("__DATA,__interpose"))) = {(const void *)(rep), (const void *)(orig)}

INTERPOSE(my_control, libusb_control_transfer);
INTERPOSE(my_bulk, libusb_bulk_transfer);
INTERPOSE(my_submit, libusb_submit_transfer);
