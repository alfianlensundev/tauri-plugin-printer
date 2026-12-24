//! Input validation shared by every backend.

use base64::{engine::general_purpose, Engine as _};

use crate::{Error, Result};

pub fn decode_id(id: &str, label: &str) -> Result<String> {
    require_non_empty(id, &format!("{label} id"))?;
    let decoded = general_purpose::STANDARD.decode(id)?;
    let value = String::from_utf8(decoded)?;
    require_non_empty(&value, &format!("decoded {label} name"))?;
    Ok(value)
}

pub fn validate_job_id(job_id: i32) -> Result<()> {
    if job_id <= 0 {
        Err(Error::InvalidInput(
            "job id must be greater than zero".into(),
        ))
    } else {
        Ok(())
    }
}

pub fn require_non_empty(value: &str, label: &str) -> Result<()> {
    if value.trim().is_empty() {
        Err(Error::InvalidInput(format!("{label} cannot be empty")))
    } else {
        Ok(())
    }
}

pub fn validate_pdf_bytes(bytes: &[u8]) -> Result<()> {
    if bytes.len() < 5 || &bytes[..5] != b"%PDF-" {
        Err(Error::InvalidInput("only PDF files are supported".into()))
    } else {
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn validates_pdf_signature() {
        assert!(validate_pdf_bytes(b"%PDF-1.7").is_ok());
        assert!(validate_pdf_bytes(b"not a PDF").is_err());
        assert!(validate_pdf_bytes(b"").is_err());
    }

    #[test]
    fn decodes_unicode_printer_id() {
        let name = "Printer Kasir – Depan";
        let id = general_purpose::STANDARD.encode(name.as_bytes());
        assert_eq!(decode_id(&id, "printer").unwrap(), name);
        assert!(decode_id("not-base64", "printer").is_err());
    }
}
