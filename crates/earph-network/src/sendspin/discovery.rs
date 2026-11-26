// ABOUTME: Reads the required Sendspin path from native DNS-SD TXT fields.
// ABOUTME: Rejects missing, malformed, and ambiguous paths before presenting a candidate.

/// A missing field represents a truncated native TXT record.
pub fn discovery_path<'a>(fields: impl IntoIterator<Item = Option<&'a [u8]>>) -> Option<&'a [u8]> {
    let mut path = None;
    for field in fields {
        let field = field?;
        let mut pair = field.splitn(2, |byte| *byte == b'=');
        if pair.next()?.eq_ignore_ascii_case(b"path") {
            let value = pair.next()?;
            if path.is_some() || value.is_empty() {
                return None;
            }
            path = Some(value);
        }
    }
    path
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_one_complete_path_is_usable() {
        for fields in [
            [b"path".as_slice(), b"PATH=/ok"],
            [b"Path=/ok".as_slice(), b"pAtH"],
            [b"Path=".as_slice(), b"path=/ok"],
            [b"path=/first".as_slice(), b"path=/second"],
        ] {
            assert!(discovery_path(fields.into_iter().map(Some)).is_none());
        }
        assert!(discovery_path([Some(b"path=/ok".as_slice()), None]).is_none());
        assert_eq!(
            discovery_path([Some(b"name=test".as_slice()), Some(b"pAtH=/a=b")]),
            Some(b"/a=b".as_slice())
        );
    }
}
