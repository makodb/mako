//! Parse HostAndPort syntax without opening a socket or doing DNS lookups.
use super::*;

pub(super) fn validate(value: &Bson) -> Result<()> {
    let path = "dropConnections.hostAndPort";
    for (i, host) in value
        .as_array()
        .ok_or_else(|| wrong_type(path, value, "array"))?
        .iter()
        .enumerate()
    {
        if matches!(host, Bson::Null | Bson::Undefined) {
            continue;
        }
        let host = host
            .as_str()
            .ok_or_else(|| wrong_type(&format!("{path}.{i}"), host, "string"))?;
        address(host)?;
    }
    Ok(())
}

fn parse_error(message: impl Into<String>) -> Error {
    Error::new(9, "FailedToParse", message)
}

pub(crate) fn address(input: &str) -> Result<()> {
    parse(input).map(|_| ())
}

pub(crate) fn parse(input: &str) -> Result<(&str, Option<u16>)> {
    let colon = input.rfind(':');
    let (host, port) = if let Some(open) = input.find('[') {
        if open != 0 {
            return Err(parse_error(format!(
                "'[' present, but not first character in {input}"
            )));
        }
        let close = input.find(']').ok_or_else(|| {
            parse_error(format!(
                "ipv6 address is missing closing ']' in hostname in {input}"
            ))
        })?;
        let port = match colon {
            Some(i) if i < close && close + 1 == input.len() => None,
            Some(i) if i < close => {
                return Err(parse_error(format!(
                    "missing colon after ']' before the port in {input}"
                )))
            }
            Some(i) if i == close + 1 => Some(&input[i + 1..]),
            _ => {
                return Err(parse_error(format!(
                    "Extraneous characters between ']' and pre-port ':' in {input}"
                )))
            }
        };
        (&input[1..close], port)
    } else {
        if input.contains(']') {
            return Err(parse_error(format!("']' present without '[' in {input}")));
        }
        if input.find(':') != colon {
            return Err(parse_error(format!("More than one ':' detected. If this is an ipv6 address, it needs to be surrounded by '[' and ']'; {input}")));
        }
        colon.map_or((input, None), |i| (&input[..i], Some(&input[i + 1..])))
    };
    if host.is_empty() {
        return Err(parse_error(format!(
            "Empty host component parsing HostAndPort from \"{input}\""
        )));
    }
    let port = if let Some(port) = port {
        if matches!(port, "" | "+" | "-") {
            return Err(parse_error("No digits"));
        }
        let number = port.parse::<i32>().map_err(|e| match e.kind() {
            std::num::IntErrorKind::PosOverflow | std::num::IntErrorKind::NegOverflow => {
                Error::new(15, "Overflow", "Overflow")
            }
            _ => parse_error("Did not consume whole string."),
        })?;
        if !(1..=65535).contains(&number) {
            return Err(parse_error(format!(
                "Port number {number} out of range parsing HostAndPort from \"{input}\""
            )));
        }
        Some(number as u16)
    } else {
        None
    };
    Ok((host, port))
}
