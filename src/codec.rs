//! Text encodings for binary files: MIME (Base64), UUEncode, XXEncode.

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Kind {
    Mime,
    Uu,
    Xx,
}

const B64: &str = "ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
const XX: &str = "+-0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz";

/// The whole encoded text file for `data`, carrying `name` as the file name.
pub fn encode(kind: Kind, name: &str, data: &[u8]) -> String {
    match kind {
        Kind::Mime => encode_mime(name, data),
        Kind::Uu | Kind::Xx => encode_uu(kind, name, data),
    }
}

/// A MIME part: base64 lines of at most 76 characters, with the headers.
fn encode_mime(name: &str, data: &[u8]) -> String {
    let body: String = data
        .chunks(3)
        .flat_map(|c| {
            let v = six_bits(c);
            (0..4).map(move |i| if i <= c.len() { B64.as_bytes()[v[i]] as char } else { '=' })
        })
        .collect();
    let mut s = format!(
        "MIME-Version: 1.0\r\nContent-Type: application/octet-stream; name=\"{name}\"\r\n\
         Content-Transfer-Encoding: base64\r\nContent-Disposition: attachment; filename=\"{name}\"\r\n\r\n"
    );
    for (i, ch) in body.chars().enumerate() {
        if i > 0 && i % 76 == 0 {
            s.push_str("\r\n");
        }
        s.push(ch);
    }
    if !body.is_empty() {
        s.push_str("\r\n");
    }
    s
}

/// A UU or XX block: 45 bytes per line, the alphabet of `kind`.
fn encode_uu(kind: Kind, name: &str, data: &[u8]) -> String {
    let sym = |v: usize| match kind {
        Kind::Xx => XX.as_bytes()[v] as char,
        _ if v == 0 => '`',
        _ => (b' ' + v as u8) as char,
    };
    let mut s = format!("begin 644 {name}\n");
    for line in data.chunks(45) {
        s.push(sym(line.len()));
        for c in line.chunks(3) {
            for v in six_bits(c) {
                s.push(sym(v));
            }
        }
        s.push('\n');
    }
    s.push(sym(0));
    s.push_str("\nend\n");
    s
}

/// Finds the format by itself. Returns (file name stored in the text, or "" if none; decoded bytes). None when nothing decodable is found.
pub fn decode(text: &str) -> Option<(String, Vec<u8>)> {
    let lines: Vec<&str> = text.lines().collect();
    if let Some(b) = lines.iter().position(|l| l.starts_with("begin ")) {
        return decode_uu(&lines, b);
    }
    if let Some(h) = lines.iter().position(|l| is_base64_header(l)) {
        return decode_mime(&lines, h);
    }
    decode_plain(text)
}

/// UU or XX block that starts at the `begin` line `b`.
fn decode_uu(lines: &[&str], b: usize) -> Option<(String, Vec<u8>)> {
    let name = lines[b].splitn(3, ' ').nth(2).unwrap_or("").trim().to_string();
    let data: Vec<&str> = lines[b + 1..].iter().copied().take_while(|l| *l != "end").collect();
    let xx = data.first().is_some_and(|l| is_xx(l));
    let mut out = Vec::new();
    for line in data {
        let mut cs = line.chars();
        let n = match cs.next() {
            Some(c) => val(c, xx)?,
            None => 0,
        };
        if n == 0 {
            break;
        }
        let vals = cs.map(|c| val(c, xx)).collect::<Option<Vec<u32>>>()?;
        out.extend(unpack(&vals, n as usize));
    }
    Some((name, out))
}

/// MIME part whose `Content-Transfer-Encoding: base64` header is at line `h`.
fn decode_mime(lines: &[&str], h: usize) -> Option<(String, Vec<u8>)> {
    let blank = lines[h..].iter().position(|l| l.is_empty()).map_or(lines.len(), |p| h + p);
    let headers = &lines[..blank];
    let name = param(headers, "filename=").or_else(|| param(headers, "name=")).unwrap_or_default();
    let body =
        lines.get(blank + 1..).unwrap_or_default().iter().take_while(|l| !l.starts_with("--")).flat_map(|l| l.chars());
    Some((name, b64(body)?))
}

/// Plain Base64 text without any header, whitespace ignored.
fn decode_plain(text: &str) -> Option<(String, Vec<u8>)> {
    let clean: String = text.chars().filter(|c| !c.is_whitespace()).collect();
    let body = clean.trim_end_matches('=');
    if body.is_empty() || body.contains('=') || clean.len() - body.len() > 2 {
        return None;
    }
    Some((String::new(), b64(body.chars())?))
}

/// True for the header line that announces a base64 MIME body (case-insensitive).
fn is_base64_header(line: &str) -> bool {
    let l = line.to_ascii_lowercase();
    l.starts_with("content-transfer-encoding:") && l.contains("base64")
}

/// Six-bit values of up to 3 bytes, zero-padded to 4 values.
fn six_bits(c: &[u8]) -> [usize; 4] {
    let w = c.iter().enumerate().fold(0u32, |w, (i, &b)| w | (b as u32) << (16 - 8 * i));
    [18, 12, 6, 0].map(|s| ((w >> s) & 63) as usize)
}

/// Value of one character: XX alphabet index, or UU's (c - 32) & 63.
fn val(c: char, xx: bool) -> Option<u32> {
    if xx {
        XX.find(c).map(|i| i as u32)
    } else {
        Some((c as u32).wrapping_sub(32) & 63)
    }
}

/// True when the first data line looks like XX (alphabet only, length matches its count).
fn is_xx(line: &str) -> bool {
    match line.chars().next().and_then(|c| XX.find(c)) {
        Some(n) => line.chars().all(|c| XX.contains(c)) && line.len() == 1 + 4 * n.div_ceil(3),
        None => false,
    }
}

/// Decodes 6-bit values of one line into `n` bytes; missing characters count as 0.
fn unpack(vals: &[u32], n: usize) -> Vec<u8> {
    let mut out: Vec<u8> = (0..n.div_ceil(3))
        .flat_map(|q| {
            let g = |i: usize| vals.get(q * 4 + i).copied().unwrap_or(0);
            let w = g(0) << 18 | g(1) << 12 | g(2) << 6 | g(3);
            [(w >> 16) as u8, (w >> 8) as u8, w as u8]
        })
        .collect();
    out.truncate(n);
    out
}

/// Standard Base64 over non-whitespace chars; stops after the first padding group.
fn b64(chars: impl Iterator<Item = char>) -> Option<Vec<u8>> {
    let mut it = chars.filter(|c| !c.is_whitespace());
    let mut out = Vec::new();
    loop {
        let quad: Vec<char> = it.by_ref().take(4).collect();
        if quad.is_empty() {
            return Some(out);
        }
        let pads = quad.iter().rev().take_while(|&&c| c == '=').count();
        let data = &quad[..quad.len() - pads];
        if data.len() < 2 {
            return None;
        }
        let vals = data.iter().map(|&c| B64.find(c).map(|i| i as u32)).collect::<Option<Vec<u32>>>()?;
        let w = (0..4).fold(0u32, |w, i| w << 6 | vals.get(i).copied().unwrap_or(0));
        out.extend_from_slice(&w.to_be_bytes()[1..1 + data.len() * 3 / 4]);
        if pads > 0 {
            return Some(out);
        }
    }
}

/// Value of a header parameter such as `filename="x"` (quotes optional, key case-insensitive).
fn param(headers: &[&str], key: &str) -> Option<String> {
    headers.iter().find_map(|line| {
        let lower = line.to_ascii_lowercase();
        lower.match_indices(key).find_map(|(p, _)| {
            if p > 0 && !matches!(lower.as_bytes()[p - 1], b' ' | b';' | b'\t') {
                return None;
            }
            let rest = line.get(p + key.len()..)?;
            let v = match rest.strip_prefix('"') {
                Some(q) => q.split('"').next().unwrap_or(""),
                None => rest.split(';').next().unwrap_or("").trim(),
            };
            Some(v.to_string())
        })
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn codec_round_trips_and_matches_reference_text() {
        let name = "my file.bin";
        for kind in [Kind::Mime, Kind::Uu, Kind::Xx] {
            for len in [0usize, 1, 2, 3, 44, 45, 46, 57, 58, 1000] {
                let data: Vec<u8> = (0..len).map(|i| (i * 7 + 3) as u8).collect();
                let text = encode(kind, name, &data);
                assert_eq!(decode(&text), Some((name.to_string(), data)), "{kind:?} len {len}");
            }
        }

        let mime_long = encode(Kind::Mime, name, &(0..1000).map(|i| (i * 7 + 3) as u8).collect::<Vec<u8>>());
        assert!(mime_long.lines().all(|l| l.len() <= 76));

        assert_eq!(encode(Kind::Uu, "cat.txt", b"Cat"), "begin 644 cat.txt\n#0V%T\n`\nend\n");
        assert_eq!(encode(Kind::Xx, "cat.txt", b"Cat"), "begin 644 cat.txt\n1Eq3o\n+\nend\n");
        assert!(encode(Kind::Mime, "a", b"Man").ends_with("\r\n\r\nTWFu\r\n"));
        assert!(encode(Kind::Mime, "a", b"Ma").ends_with("\r\n\r\nTWE=\r\n"));

        assert_eq!(decode("Zm9vYmFy"), Some((String::new(), b"foobar".to_vec())));
        assert_eq!(decode("!!! not encoded !!!"), None);
        assert_eq!(decode(""), None);

        // UU data line with trailing backticks stripped still decodes.
        let enc = encode(Kind::Uu, "z", &[0, 0, 0]);
        let mut lines: Vec<String> = enc.lines().map(String::from).collect();
        lines[1] = lines[1].trim_end_matches('`').to_string();
        assert_eq!(decode(&lines.join("\n")), Some(("z".to_string(), vec![0, 0, 0])));
    }
}
