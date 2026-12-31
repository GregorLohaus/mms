use crate::model::Note;

const DIVISION: u16 = 480;

fn vlq(mut value: u32, out: &mut Vec<u8>) {
    let mut bytes = vec![(value & 0x7f) as u8];
    value >>= 7;
    while value > 0 {
        bytes.push(((value & 0x7f) as u8) | 0x80);
        value >>= 7;
    }
    out.extend(bytes.iter().rev());
}

pub fn write(notes: &[Note], tempo: f64, beats_per_bar: u32, length: f64) -> Vec<u8> {
    let tick = |beat: f64| (beat.max(0.0) * DIVISION as f64).round() as u32;
    let mut events: Vec<(u32, u8, [u8; 3])> = Vec::new();
    for n in notes {
        let velocity = ((n.velocity * 127.0).round() as u8).clamp(1, 127);
        events.push((tick(n.start), 1, [0x90, n.pitch & 127, velocity]));
        events.push((tick(n.end()), 0, [0x80, n.pitch & 127, 0]));
    }
    events.sort_by_key(|e| (e.0, e.1));

    let mut track = Vec::new();
    let mpq = (60_000_000.0 / tempo.max(1.0)).round() as u32;
    track.extend_from_slice(&[0x00, 0xff, 0x51, 0x03, (mpq >> 16) as u8, (mpq >> 8) as u8, mpq as u8]);
    track.extend_from_slice(&[0x00, 0xff, 0x58, 0x04, beats_per_bar.clamp(1, 255) as u8, 2, 24, 8]);
    let mut last = 0;
    for (t, _, data) in &events {
        vlq(t - last, &mut track);
        track.extend_from_slice(data);
        last = *t;
    }
    vlq(tick(length).saturating_sub(last), &mut track);
    track.extend_from_slice(&[0xff, 0x2f, 0x00]);

    let mut out = Vec::new();
    out.extend_from_slice(b"MThd");
    out.extend_from_slice(&6u32.to_be_bytes());
    out.extend_from_slice(&0u16.to_be_bytes());
    out.extend_from_slice(&1u16.to_be_bytes());
    out.extend_from_slice(&DIVISION.to_be_bytes());
    out.extend_from_slice(b"MTrk");
    out.extend_from_slice(&(track.len() as u32).to_be_bytes());
    out.extend_from_slice(&track);
    out
}

pub struct Imported {
    pub notes: Vec<Note>,
    pub length: f64,
}

struct Reader<'a> {
    data: &'a [u8],
    pos: usize,
}

impl Reader<'_> {
    fn byte(&mut self) -> Result<u8, String> {
        let b = *self.data.get(self.pos).ok_or("unexpected end of MIDI data")?;
        self.pos += 1;
        Ok(b)
    }

    fn vlq(&mut self) -> Result<u32, String> {
        let mut value = 0u32;
        for _ in 0..4 {
            let b = self.byte()?;
            value = (value << 7) | (b & 0x7f) as u32;
            if b & 0x80 == 0 {
                return Ok(value);
            }
        }
        Err("invalid variable-length value".into())
    }

    fn skip(&mut self, n: usize) -> Result<(), String> {
        if self.pos + n > self.data.len() {
            return Err("unexpected end of MIDI data".into());
        }
        self.pos += n;
        Ok(())
    }
}

pub fn read(data: &[u8]) -> Result<Imported, String> {
    if data.len() < 14 || &data[0..4] != b"MThd" {
        return Err("not a MIDI file".into());
    }
    let header_len = u32::from_be_bytes(data[4..8].try_into().unwrap()) as usize;
    let tracks = u16::from_be_bytes(data[10..12].try_into().unwrap());
    let division = u16::from_be_bytes(data[12..14].try_into().unwrap());
    if division & 0x8000 != 0 || division == 0 {
        return Err("SMPTE time division is not supported".into());
    }
    let per_beat = division as f64;
    let mut pos = 8 + header_len;
    let mut notes = Vec::new();
    let mut end = 0u32;
    for _ in 0..tracks {
        if pos + 8 > data.len() {
            break;
        }
        let len = u32::from_be_bytes(data[pos + 4..pos + 8].try_into().unwrap()) as usize;
        let chunk = data.get(pos + 8..pos + 8 + len).ok_or("truncated MIDI track")?;
        let is_track = &data[pos..pos + 4] == b"MTrk";
        pos += 8 + len;
        if !is_track {
            continue;
        }
        let mut r = Reader { data: chunk, pos: 0 };
        let mut time = 0u32;
        let mut status = 0u8;
        let mut open: Vec<(u8, u8, u32, u8)> = Vec::new();
        while r.pos < chunk.len() {
            time += r.vlq()?;
            let mut b = r.byte()?;
            if b == 0xff {
                let kind = r.byte()?;
                let n = r.vlq()? as usize;
                r.skip(n)?;
                if kind == 0x2f {
                    end = end.max(time);
                    break;
                }
                continue;
            }
            if b == 0xf0 || b == 0xf7 {
                let n = r.vlq()? as usize;
                r.skip(n)?;
                continue;
            }
            let first = if b & 0x80 != 0 {
                status = b;
                r.byte()?
            } else {
                let data = b;
                b = status;
                data
            };
            let channel = status & 0x0f;
            match status & 0xf0 {
                0x90 | 0x80 => {
                    let velocity = r.byte()?;
                    let on = status & 0xf0 == 0x90 && velocity > 0;
                    if on {
                        open.push((channel, first, time, velocity));
                    } else if let Some(i) = open.iter().position(|o| o.0 == channel && o.1 == first) {
                        let (_, pitch, start, vel) = open.remove(i);
                        notes.push(Note::new(
                            pitch,
                            start as f64 / per_beat,
                            (time.saturating_sub(start)).max(1) as f64 / per_beat,
                            vel as f32 / 127.0,
                        ));
                    }
                }
                0xa0 | 0xb0 | 0xe0 => {
                    r.byte()?;
                }
                0xc0 | 0xd0 => {}
                _ => return Err(format!("unexpected MIDI status {b:#x}")),
            }
            end = end.max(time);
        }
        for (_, pitch, start, vel) in open {
            notes.push(Note::new(pitch, start as f64 / per_beat, (end.saturating_sub(start)).max(1) as f64 / per_beat, vel as f32 / 127.0));
        }
    }
    notes.sort_by(|a, b| a.start.total_cmp(&b.start).then(a.pitch.cmp(&b.pitch)));
    for (i, n) in notes.iter_mut().enumerate() {
        n.id = i as u32 + 1;
    }
    Ok(Imported {
        notes,
        length: end as f64 / per_beat,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trips_notes() {
        let notes = vec![
            Note::new(60, 0.0, 1.0, 0.8),
            Note::new(64, 0.5, 0.25, 0.5),
            Note::new(60, 1.0, 2.0, 1.0),
        ];
        let bytes = write(&notes, 124.0, 4, 4.0);
        let back = read(&bytes).unwrap();
        assert_eq!(back.length, 4.0);
        assert_eq!(back.notes.len(), 3);
        for (a, b) in notes.iter().zip(&back.notes) {
            assert_eq!(a.pitch, b.pitch);
            assert_eq!(a.start, b.start);
            assert_eq!(a.length, b.length);
            assert!((a.velocity - b.velocity).abs() < 0.01);
        }
    }

    #[test]
    fn rejects_non_midi() {
        assert!(read(b"RIFF\x24\0\0\0WAVEfmt \x10\0\0\0").is_err());
    }
}
