//! A fragmented MP4 (ISO BMFF) writer for one H.264 video track.
//!
//! The header (`ftyp` + `moov`, with an empty sample table and `mvex`) is written first; then each group of pictures
//! becomes a `moof` + `mdat` fragment, written and flushed as soon as it is complete. A file cut off at any point (a
//! crash, a pulled SD card, a flat battery) plays up to its last complete fragment: nothing has to be patched at the
//! end. QuickTime, VLC, ffmpeg and browsers all play it.

use std::io::{self, Write};

/// One encoded picture: H.264 NAL units without start codes (SPS / PPS are kept for the header, not stored here).
pub struct Sample {
    pub nals: Vec<Vec<u8>>,
    /// Decode (= presentation) time, in timescale units.
    pub time: u64,
    pub key: bool,
}

pub struct Mp4Writer<W: Write> {
    out: W,
    timescale: u32,
    seq: u32,
    pending: Vec<Sample>,
    /// Bytes written so far.
    pub bytes: u64,
}

/// Picture geometry for the header: stored size and the pixel aspect ratio (h_spacing : v_spacing).
#[derive(Clone, Copy, Debug)]
pub struct Geometry {
    pub width: u16,
    pub height: u16,
    pub par: (u32, u32),
}

impl Geometry {
    /// 720-wide analog video shown 4:3.
    pub fn analog_4_3(width: u16, height: u16) -> Self {
        // display width = height * 4/3; par = display / stored
        let dw = u32::from(height) * 4 / 3;
        let g = gcd(dw, u32::from(width));
        Geometry {
            width,
            height,
            par: (dw / g, u32::from(width) / g),
        }
    }
    fn display_width(&self) -> u32 {
        u32::from(self.width) * self.par.0 / self.par.1
    }
}

fn gcd(a: u32, b: u32) -> u32 {
    if b == 0 { a } else { gcd(b, a % b) }
}

/// A box: size, type and body.
fn bx(kind: &[u8; 4], body: &[u8]) -> Vec<u8> {
    let mut v = Vec::with_capacity(body.len() + 8);
    v.extend_from_slice(&(body.len() as u32 + 8).to_be_bytes());
    v.extend_from_slice(kind);
    v.extend_from_slice(body);
    v
}

/// A full box: version and flags first.
fn fbx(kind: &[u8; 4], version: u8, flags: u32, body: &[u8]) -> Vec<u8> {
    let mut b = Vec::with_capacity(body.len() + 4);
    b.push(version);
    b.extend_from_slice(&flags.to_be_bytes()[1..]);
    b.extend_from_slice(body);
    bx(kind, &b)
}

fn cat(parts: &[&[u8]]) -> Vec<u8> {
    parts.concat()
}

const MATRIX: [u32; 9] = [0x0001_0000, 0, 0, 0, 0x0001_0000, 0, 0, 0, 0x4000_0000];

impl<W: Write> Mp4Writer<W> {
    /// Writes the header. `sps` / `pps`: the encoder's parameter sets, without start codes.
    pub fn new(
        mut out: W,
        timescale: u32,
        g: Geometry,
        sps: &[u8],
        pps: &[u8],
    ) -> io::Result<Self> {
        let ftyp = bx(
            b"ftyp",
            &cat(&[b"isom", &0x200u32.to_be_bytes(), b"isomiso2iso6avc1mp41"]),
        );
        let mut matrix = Vec::new();
        for m in MATRIX {
            matrix.extend_from_slice(&m.to_be_bytes());
        }
        let mvhd = fbx(
            b"mvhd",
            0,
            0,
            &cat(&[
                &[0; 8],                       // creation, modification
                &timescale.to_be_bytes(),      //
                &0u32.to_be_bytes(),           // duration: unknown (fragments)
                &0x0001_0000u32.to_be_bytes(), // rate 1.0
                &0x0100u16.to_be_bytes(),      // volume 1.0
                &[0; 10],
                &matrix,
                &[0; 24],
                &2u32.to_be_bytes(), // next track id
            ]),
        );
        let tkhd = fbx(
            b"tkhd",
            0,
            3, // enabled, in movie
            &cat(&[
                &[0; 8],
                &1u32.to_be_bytes(), // track id
                &[0; 4],
                &0u32.to_be_bytes(), // duration
                &[0; 8],
                &[0; 4], // layer, alternate group
                &[0; 4], // volume, reserved
                &matrix,
                &(g.display_width() << 16).to_be_bytes(),
                &(u32::from(g.height) << 16).to_be_bytes(),
            ]),
        );
        let mdhd = fbx(
            b"mdhd",
            0,
            0,
            &cat(&[
                &[0; 8],
                &timescale.to_be_bytes(),
                &0u32.to_be_bytes(),
                &0x55c4u16.to_be_bytes(),
                &[0; 2],
            ]),
        );
        let hdlr = fbx(
            b"hdlr",
            0,
            0,
            &cat(&[&[0; 4], b"vide", &[0; 12], b"FPV_Snowcatcher video\0"]),
        );
        let vmhd = fbx(b"vmhd", 0, 1, &[0; 8]);
        let dinf = bx(
            b"dinf",
            &fbx(
                b"dref",
                0,
                0,
                &cat(&[&1u32.to_be_bytes(), &fbx(b"url ", 0, 1, &[])]),
            ),
        );
        let avcc = bx(
            b"avcC",
            &cat(&[
                &[1, sps[1], sps[2], sps[3], 0xff, 0xe1],
                &(sps.len() as u16).to_be_bytes(),
                sps,
                &[1],
                &(pps.len() as u16).to_be_bytes(),
                pps,
            ]),
        );
        let pasp = bx(
            b"pasp",
            &cat(&[&g.par.0.to_be_bytes(), &g.par.1.to_be_bytes()]),
        );
        let mut name = [0u8; 32];
        let n = b"H.264";
        name[0] = n.len() as u8;
        name[1..=n.len()].copy_from_slice(n);
        let avc1 = bx(
            b"avc1",
            &cat(&[
                &[0; 6],
                &1u16.to_be_bytes(), // data reference index
                &[0; 16],
                &g.width.to_be_bytes(),
                &g.height.to_be_bytes(),
                &0x0048_0000u32.to_be_bytes(), // 72 dpi
                &0x0048_0000u32.to_be_bytes(),
                &[0; 4],
                &1u16.to_be_bytes(), // frames per sample
                &name,
                &0x0018u16.to_be_bytes(), // depth
                &(-1i16).to_be_bytes(),
                &avcc,
                &pasp,
            ]),
        );
        let stsd = fbx(b"stsd", 0, 0, &cat(&[&1u32.to_be_bytes(), &avc1]));
        let empty = 0u32.to_be_bytes();
        let stbl = bx(
            b"stbl",
            &cat(&[
                &stsd,
                &fbx(b"stts", 0, 0, &empty),
                &fbx(b"stsc", 0, 0, &empty),
                &fbx(b"stsz", 0, 0, &[0; 8]),
                &fbx(b"stco", 0, 0, &empty),
            ]),
        );
        let minf = bx(b"minf", &cat(&[&vmhd, &dinf, &stbl]));
        let mdia = bx(b"mdia", &cat(&[&mdhd, &hdlr, &minf]));
        let trak = bx(b"trak", &cat(&[&tkhd, &mdia]));
        let trex = fbx(
            b"trex",
            0,
            0,
            &cat(&[&1u32.to_be_bytes(), &1u32.to_be_bytes(), &[0; 12]]),
        );
        let mvex = bx(b"mvex", &trex);
        let moov = bx(b"moov", &cat(&[&mvhd, &trak, &mvex]));
        out.write_all(&ftyp)?;
        out.write_all(&moov)?;
        out.flush()?;
        Ok(Mp4Writer {
            out,
            timescale,
            seq: 0,
            pending: Vec::new(),
            bytes: (ftyp.len() + moov.len()) as u64,
        })
    }

    pub fn timescale(&self) -> u32 {
        self.timescale
    }

    /// Adds a picture. A key picture first writes out the fragment before it.
    pub fn push(&mut self, s: Sample) -> io::Result<()> {
        if s.key && !self.pending.is_empty() {
            self.flush_fragment(s.time)?;
        }
        self.pending.push(s);
        Ok(())
    }

    /// Writes the pictures held so far as one fragment. `next_time`: when the picture after the last one starts
    /// (its duration).
    pub fn flush_fragment(&mut self, next_time: u64) -> io::Result<()> {
        if self.pending.is_empty() {
            return Ok(());
        }
        self.seq += 1;
        let n = self.pending.len();
        let base = self.pending[0].time;
        let mut trun_body = Vec::with_capacity(12 + n * 12);
        trun_body.extend_from_slice(&(n as u32).to_be_bytes());
        let data_offset_pos = trun_body.len();
        trun_body.extend_from_slice(&0u32.to_be_bytes()); // data offset, patched below
        let mut mdat_body = Vec::new();
        for (i, s) in self.pending.iter().enumerate() {
            let end = self.pending.get(i + 1).map_or(next_time, |x| x.time);
            let dur = end.saturating_sub(s.time).max(1) as u32;
            let start = mdat_body.len();
            for nal in &s.nals {
                mdat_body.extend_from_slice(&(nal.len() as u32).to_be_bytes());
                mdat_body.extend_from_slice(nal);
            }
            let size = (mdat_body.len() - start) as u32;
            let flags: u32 = if s.key { 0x0200_0000 } else { 0x0101_0000 };
            trun_body.extend_from_slice(&dur.to_be_bytes());
            trun_body.extend_from_slice(&size.to_be_bytes());
            trun_body.extend_from_slice(&flags.to_be_bytes());
        }
        let mfhd = fbx(b"mfhd", 0, 0, &self.seq.to_be_bytes());
        let tfhd = fbx(b"tfhd", 0, 0x02_0000, &1u32.to_be_bytes()); // default-base-is-moof
        let tfdt = fbx(b"tfdt", 1, 0, &base.to_be_bytes());
        // trun: data offset, per-sample duration, size and flags
        let trun_len = 8 + 4 + trun_body.len();
        let moof_len = 8 + mfhd.len() + 8 + tfhd.len() + tfdt.len() + trun_len;
        let off = (moof_len + 8) as u32;
        trun_body[data_offset_pos..data_offset_pos + 4].copy_from_slice(&off.to_be_bytes());
        let trun = fbx(b"trun", 0, 0x0701, &trun_body);
        let traf = bx(b"traf", &cat(&[&tfhd, &tfdt, &trun]));
        let moof = bx(b"moof", &cat(&[&mfhd, &traf]));
        debug_assert_eq!(moof.len(), moof_len);
        let mdat_head = cat(&[&(mdat_body.len() as u32 + 8).to_be_bytes(), b"mdat"]);
        self.out.write_all(&moof)?;
        self.out.write_all(&mdat_head)?;
        self.out.write_all(&mdat_body)?;
        self.out.flush()?;
        self.bytes += (moof.len() + mdat_head.len() + mdat_body.len()) as u64;
        self.pending.clear();
        Ok(())
    }

    /// Writes out what is held and returns the output.
    pub fn finish(mut self, end_time: u64) -> io::Result<W> {
        self.flush_fragment(end_time)?;
        Ok(self.out)
    }

    pub fn get_ref(&self) -> &W {
        &self.out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn geometry_4_3() {
        let g = Geometry::analog_4_3(720, 480);
        assert_eq!(g.par, (8, 9));
        assert_eq!(g.display_width(), 640);
        let p = Geometry::analog_4_3(720, 576);
        assert_eq!(p.par, (16, 15));
        assert_eq!(p.display_width(), 768);
    }

    #[test]
    fn fragments_are_well_formed() {
        let sps = [0x67, 0x42, 0xc0, 0x1e, 0x01];
        let pps = [0x68, 0xce, 0x3c, 0x80];
        let mut w = Mp4Writer::new(
            Vec::new(),
            60000,
            Geometry::analog_4_3(720, 480),
            &sps,
            &pps,
        )
        .unwrap();
        for i in 0..5u64 {
            w.push(Sample {
                nals: vec![vec![0x65, 1, 2, 3]],
                time: i * 1001,
                key: i % 3 == 0,
            })
            .unwrap();
        }
        let out = w.finish(5 * 1001).unwrap();
        // walk the top-level boxes: they must tile the file exactly
        let (mut p, mut kinds) = (0usize, Vec::new());
        while p < out.len() {
            let size = u32::from_be_bytes(out[p..p + 4].try_into().unwrap()) as usize;
            kinds.push(String::from_utf8_lossy(&out[p + 4..p + 8]).to_string());
            assert!(size >= 8);
            p += size;
        }
        assert_eq!(p, out.len());
        assert_eq!(kinds, ["ftyp", "moov", "moof", "mdat", "moof", "mdat"]);
    }
}
