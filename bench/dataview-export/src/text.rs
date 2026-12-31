//! Reading a text file whatever Windows tools wrote it.

/// UTF-8, or UTF-16 with a byte order mark. Anything else is refused: a leak
/// check that cannot read a file must not pass it.
pub fn decode(bytes: &[u8]) -> Result<String, String> {
    let other = || "not UTF-8 or UTF-16 text; save it as UTF-8".to_owned();
    let utf16 = |rest: &[u8], unit: fn([u8; 2]) -> u16| {
        if !rest.len().is_multiple_of(2) {
            return Err(other());
        }
        let units = rest.chunks_exact(2).map(|c| unit([c[0], c[1]]));
        char::decode_utf16(units)
            .collect::<Result<String, _>>()
            .map_err(|_| other())
    };
    let text = match bytes {
        [0xff, 0xfe, rest @ ..] => utf16(rest, u16::from_le_bytes)?,
        [0xfe, 0xff, rest @ ..] => utf16(rest, u16::from_be_bytes)?,
        [0xef, 0xbb, 0xbf, rest @ ..] => String::from_utf8(rest.to_vec()).map_err(|_| other())?,
        _ => String::from_utf8(bytes.to_vec()).map_err(|_| other())?,
    };
    // UTF-16 without a mark reads as UTF-8 full of zeros.
    if text.contains('\0') {
        return Err(other());
    }
    Ok(text)
}
