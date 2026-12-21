//! Structural validation of a Java Edition level.dat, without constructing a tree of tags.
use anyhow::{bail, ensure, Context, Result};
const MAX_LEVEL: usize = 64 << 20;
struct Cursor<'a>(&'a [u8]);

impl<'a> Cursor<'a> {
    fn bytes(&mut self, n: usize) -> Result<&'a [u8]> {
        let (part, rest) = self.0.split_at_checked(n).context("Оборванный тег NBT")?;
        self.0 = rest;
        Ok(part)
    }
    fn byte(&mut self) -> Result<u8> {
        Ok(self.bytes(1)?[0])
    }
    fn string(&mut self) -> Result<&'a [u8]> {
        let n = u16::from_be_bytes(self.bytes(2)?.try_into().unwrap());
        self.bytes(n as usize)
    }
    fn size(&mut self) -> Result<usize> {
        let n = i32::from_be_bytes(self.bytes(4)?.try_into().unwrap());
        usize::try_from(n).context("Отрицательная длина NBT")
    }
    fn tag(&mut self, kind: u8, depth: u16) -> Result<()> {
        ensure!(depth <= 128, "Слишком глубокий NBT");
        match kind {
            1..=6 => {
                self.bytes([0, 1, 2, 4, 8, 4, 8][kind as usize])?;
            }
            7 | 11 | 12 => {
                let width = match kind {
                    7 => 1,
                    11 => 4,
                    _ => 8,
                };
                let n = self
                    .size()?
                    .checked_mul(width)
                    .context("Длина массива NBT")?;
                self.bytes(n)?;
            }
            8 => {
                self.string()?;
            }
            9 => {
                let item = self.byte()?;
                let count = self.size()?;
                ensure!(
                    count <= self.0.len() && item <= 12 && (count == 0 || item > 0),
                    "Некорректный список NBT"
                );
                for _ in 0..count {
                    self.tag(item, depth + 1)?;
                }
            }
            10 => {
                let mut has_data = false;
                loop {
                    let child = self.byte()?;
                    if child == 0 {
                        break;
                    }
                    let name = self.string()?;
                    if depth == 0 && name == b"Data" {
                        ensure!(!has_data && child == 10, "Неверный тег Data");
                        has_data = true;
                    }
                    self.tag(child, depth + 1)?;
                }
                ensure!(depth > 0 || has_data, "В level.dat нет описания Data");
            }
            _ => bail!("Неизвестный тег NBT {kind}"),
        }
        Ok(())
    }
}

pub(super) fn level(data: impl std::io::Read) -> Result<()> {
    use std::io::Read;
    let mut decoded = Vec::new();
    flate2::read::GzDecoder::new(data)
        .take(MAX_LEVEL as u64 + 1)
        .read_to_end(&mut decoded)?;
    ensure!(decoded.len() <= MAX_LEVEL, "Слишком большой level.dat");
    let mut nbt = Cursor(&decoded);
    ensure!(
        nbt.byte()? == 10,
        "Корень level.dat должен иметь тип Compound"
    );
    nbt.string()?;
    nbt.tag(10, 0)?;
    ensure!(nbt.0.is_empty(), "Лишние байты в level.dat");
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;
    fn check(raw: &[u8]) -> Result<()> {
        let mut gz = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
        gz.write_all(raw)?;
        level(&gz.finish()?[..])
    }
    #[test]
    fn level_checks_nested_payload_even_with_valid_crc() {
        check(b"\x0a\0\0\x0a\0\x04Data\x09\0\x01L\x03\0\0\0\x01\0\0\0\x03\0\0").unwrap();
        for bad in [
            &b"\x0a\0\0\0"[..],
            b"\x0a\0\0\x0a\0\x04Data\x09\0\x01L\x03\0\0\0\x02\0\0\0\x03\0\0",
            b"\x0a\0\0\x0a\0\x04Data\x07\0\0\xff\xff\xff\xff\0\0",
            b"\x0a\0\0\x0a\0\x04Data\0\0\0",
            b"\x0a\0\0\x0a\0\x04Data\0",
        ] {
            assert!(check(bad).is_err());
        }
    }
}
