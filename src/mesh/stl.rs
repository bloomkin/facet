use super::{Mesh, MeshBuilder, Units, check_cancelled};
use std::io::{self, BufRead, BufReader, Read, Seek, SeekFrom};
use std::sync::atomic::AtomicBool;

pub(super) fn read(
    input: &mut (impl Read + Seek),
    vertex_capacity: usize,
    cancelled: &AtomicBool,
) -> io::Result<Mesh> {
    let length = input.seek(SeekFrom::End(0))?;
    input.rewind()?;
    // Binary STL headers can also start with "solid". Match the record count first.
    if length >= 84 {
        let mut header = [0; 84];
        input.read_exact(&mut header)?;
        let count = u32::from_le_bytes(header[80..].try_into().unwrap());
        if length == 84 + 50 * u64::from(count) {
            return binary(input, count as usize, cancelled);
        }
        // A truncated binary file can contain megabytes without a newline.
        if header.contains(&0) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "Binary STL size does not match its triangle count",
            ));
        }
        input.rewind()?;
    }
    let estimated = if vertex_capacity > 0 {
        vertex_capacity
    } else {
        // An ASCII STL facet is ~150-220 bytes; pre-size to avoid mmap doubling copies.
        ((length / 180) as usize).saturating_mul(3)
    };
    ascii(BufReader::with_capacity(64 * 1024, input), estimated, cancelled)
}

fn binary(mut input: impl Read, mut count: usize, cancelled: &AtomicBool) -> io::Result<Mesh> {
    let mut builder = MeshBuilder::with_capacity(count * 3)?;
    let mut buffer = vec![0; 50 * count.min(4096)];
    while count > 0 {
        check_cancelled(cancelled)?;
        let n = count.min(buffer.len() / 50);
        input.read_exact(&mut buffer[..n * 50])?;
        for record in buffer[..n * 50].as_chunks::<50>().0 {
            // Skip the stored normal and attribute. STL coordinates are little-endian.
            let points: [[f32; 3]; 3] = bytemuck::pod_read_unaligned(&record[12..48]);
            if !points.iter().flatten().all(|v| v.is_finite()) {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "Non-finite STL coordinate",
                ));
            }
            builder.triangle(points.map(|v| v.map(f64::from)))?;
        }
        count -= n;
    }
    builder.finish(Units::Unspecified, cancelled)
}

fn invalid() -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, "Invalid ASCII STL")
}

// Keep one line buffer across facets. A token owns no memory and lives only
// until the next read, even for files with millions of coordinates.
fn line<'a>(
    input: &mut impl BufRead,
    buf: &'a mut String,
) -> io::Result<std::str::SplitAsciiWhitespace<'a>> {
    loop {
        buf.clear();
        if input.read_line(buf)? == 0 || !buf.trim_ascii().is_empty() {
            return Ok(buf.split_ascii_whitespace());
        }
    }
}

fn vector(mut words: std::str::SplitAsciiWhitespace<'_>) -> io::Result<[f64; 3]> {
    let mut point = [0.; 3];
    for axis in &mut point {
        let v = words
            .next()
            .ok_or_else(invalid)?
            .parse::<f32>()
            .map_err(|_| invalid())?;
        if !v.is_finite() {
            return Err(invalid());
        }
        *axis = f64::from(v);
    }
    if words.next().is_some() {
        return Err(invalid());
    }
    Ok(point)
}

fn ascii(mut input: impl BufRead, capacity: usize, cancelled: &AtomicBool) -> io::Result<Mesh> {
    let mut buf = String::new();
    let mut in_solid = false;
    let mut builder = MeshBuilder::with_capacity(capacity)?;
    let mut facets = 0usize;
    loop {
        if facets & 1023 == 0 {
            check_cancelled(cancelled)?;
        }
        let mut header = line(&mut input, &mut buf)?;
        match header.next() {
            None if !in_solid => break,
            Some("solid") if !in_solid => {
                in_solid = true;
                continue;
            }
            Some("endsolid") if in_solid => {
                in_solid = false;
                continue;
            }
            Some("facet") if in_solid && header.next() == Some("normal") => {
                // Skip parsing the discarded facet normal; builder.triangle recomputes it.
                if header.next().is_none()
                    || header.next().is_none()
                    || header.next().is_none()
                    || header.next().is_some()
                {
                    return Err(invalid());
                }
            }
            _ => return Err(invalid()),
        }
        if !line(&mut input, &mut buf)?.eq(["outer", "loop"]) {
            return Err(invalid());
        }
        let mut points = [[0.; 3]; 3];
        for point in &mut points {
            let mut words = line(&mut input, &mut buf)?;
            if words.next() != Some("vertex") {
                return Err(invalid());
            }
            *point = vector(words)?;
        }
        if !line(&mut input, &mut buf)?.eq(["endloop"])
            || !line(&mut input, &mut buf)?.eq(["endfacet"])
        {
            return Err(invalid());
        }
        builder.triangle(points)?;
        facets += 1;
    }
    builder.finish(Units::Unspecified, cancelled)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_incomplete_and_nonfinite_models_before_reloading() {
        let parse = |bytes: &[u8]| read(&mut io::Cursor::new(bytes), 0, &AtomicBool::new(false));
        let mut bytes = vec![0; 84];
        bytes[..6].copy_from_slice(b"solid ");
        bytes[80..].copy_from_slice(&1u32.to_le_bytes());
        bytes.extend_from_slice(bytemuck::cast_slice(&[
            0f32, 0., 0., 0., 0., 0., 1., 0., 0., 0., 1., 0.,
        ]));
        bytes.extend_from_slice(&[0, 0]);
        assert_eq!(parse(&bytes).unwrap().info.triangles, 1);
        assert!(parse(&bytes[..bytes.len() - 1]).is_err());
        bytes[96..100].copy_from_slice(&(-2e38f32).to_le_bytes());
        bytes[108..112].copy_from_slice(&2e38f32.to_le_bytes());
        assert_eq!(
            parse(&bytes).err().unwrap().kind(),
            io::ErrorKind::InvalidData
        );
        bytes[96..100].copy_from_slice(&f32::NAN.to_le_bytes());
        assert!(parse(&bytes).is_err());
        let ascii = "solid part\r\nfacet normal 0 0 1\r\nouter loop\r\nvertex 0 0 0\r\nvertex 1 0 0\r\nvertex 0 1 0\r\nendloop\r\nendfacet\r\nendsolid part\r\n";
        assert_eq!(parse(ascii.repeat(2).as_bytes()).unwrap().info.triangles, 2);
        for malformed in [
            ascii.replace("vertex 1", "vertex inf"),
            ascii.replace("endfacet", "bad"),
            ascii.replace("endsolid part", ""),
        ] {
            assert!(parse(malformed.as_bytes()).is_err());
        }
    }
}
