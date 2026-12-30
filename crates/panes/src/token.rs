//! What the tools of a program have to be asked with.

/// A new random token: 32 bytes in hex.
pub fn new() -> std::io::Result<String> {
    let mut bytes = [0u8; 32];
    getrandom::fill(&mut bytes).map_err(std::io::Error::other)?;
    Ok(bytes.iter().map(|b| format!("{b:02x}")).collect())
}

#[cfg(test)]
mod tests {
    #[test]
    fn tokens_differ() {
        let (a, b) = (super::new().unwrap(), super::new().unwrap());
        assert_eq!(a.len(), 64);
        assert_ne!(a, b);
    }
}
