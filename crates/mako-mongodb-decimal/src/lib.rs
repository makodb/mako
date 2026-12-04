//! Pure arithmetic on the 16-byte BID encoding used by BSON Decimal128.
//! Parsing, type validation and expression errors belong to the server crate.

unsafe extern "C" {
    fn mako_decimal_math(operation: u32, input: *const u8, base: *const u8, output: *mut u8);
}

fn evaluate(operation: u32, input: [u8; 16], base: [u8; 16]) -> [u8; 16] {
    let mut output = [0; 16];
    // SAFETY: Each pointer refers to a distinct live 16-byte array. The C bridge
    // copies exactly that width, retains no pointers and initializes all output
    // bytes. Its rounding mode and status flags are local to this invocation.
    unsafe {
        mako_decimal_math(
            operation,
            input.as_ptr(),
            base.as_ptr(),
            output.as_mut_ptr(),
        )
    };
    output
}

pub fn ln(input: [u8; 16]) -> [u8; 16] {
    evaluate(0, input, [0; 16])
}

pub fn log10(input: [u8; 16]) -> [u8; 16] {
    evaluate(1, input, [0; 16])
}

pub fn log2(input: [u8; 16]) -> [u8; 16] {
    evaluate(2, input, [0; 16])
}

/// Generic bases divide separately rounded decimal natural logarithms.
pub fn log(input: [u8; 16], base: [u8; 16]) -> [u8; 16] {
    evaluate(3, input, base)
}

pub fn exp(input: [u8; 16]) -> [u8; 16] {
    evaluate(4, input, [0; 16])
}

/// Powers use specialized base kernels and retain the reference's output cohort.
pub fn pow(input: [u8; 16], exponent: [u8; 16]) -> [u8; 16] {
    evaluate(5, input, exponent)
}

#[derive(Clone, Copy, PartialEq, Eq)]
#[repr(u32)]
pub enum Trigonometric {
    Acos,
    Acosh,
    Asin,
    Asinh,
    Atan,
    Atanh,
    Cos,
    Cosh,
    Sin,
    Sinh,
    Tan,
    Tanh,
    DegreesToRadians,
    RadiansToDegrees,
}

pub fn trigonometric(operation: Trigonometric, input: [u8; 16]) -> [u8; 16] {
    evaluate(6 + operation as u32, input, [0; 16])
}

pub fn atan2(y: [u8; 16], x: [u8; 16]) -> [u8; 16] {
    evaluate(20, y, x)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn bytes(hex: &str) -> [u8; 16] {
        let mut result = [0; 16];
        for (byte, pair) in result.iter_mut().zip(hex.as_bytes().chunks_exact(2)) {
            *byte = u8::from_str_radix(std::str::from_utf8(pair).unwrap(), 16).unwrap();
        }
        assert_eq!(hex.len(), 32);
        result
    }

    #[test]
    fn logarithms_match_captured_decimal_bytes() {
        for (index, line) in include_str!("../tests/fixtures/logarithms.tsv")
            .lines()
            .filter(|line| !line.starts_with('#'))
            .enumerate()
        {
            let fields: Vec<_> = line.split('\t').collect();
            let input = bytes(fields[1]);
            let actual = match fields[0] {
                "0" => ln(input),
                "1" => log10(input),
                "2" => log2(input),
                "3" => log(input, bytes(fields[2])),
                _ => panic!("unknown fixture operation"),
            };
            assert_eq!(actual, bytes(fields[3]), "fixture {index}");
        }
    }

    #[test]
    fn exponentials_match_captured_decimal_bytes() {
        for (index, line) in include_str!("../tests/fixtures/exponentials.tsv")
            .lines()
            .filter(|line| !line.starts_with('#'))
            .enumerate()
        {
            let fields: Vec<_> = line.split('\t').collect();
            let input = bytes(fields[1]);
            let actual = match fields[0] {
                "0" => exp(input),
                "1" => pow(input, bytes(fields[2])),
                _ => panic!("unknown fixture operation"),
            };
            assert_eq!(actual, bytes(fields[3]), "fixture {index}");
        }
    }

    #[test]
    fn trigonometric_functions_match_captured_decimal_bytes() {
        use Trigonometric::*;
        let operations = [
            Acos,
            Acosh,
            Asin,
            Asinh,
            Atan,
            Atanh,
            Cos,
            Cosh,
            Sin,
            Sinh,
            Tan,
            Tanh,
            DegreesToRadians,
            RadiansToDegrees,
        ];
        for (index, line) in include_str!("../tests/fixtures/trigonometric.tsv")
            .lines()
            .filter(|line| !line.starts_with('#'))
            .enumerate()
        {
            let fields: Vec<_> = line.split('\t').collect();
            let operation = fields[0].parse::<usize>().unwrap();
            let input = bytes(fields[1]);
            let actual = if operation == 14 {
                atan2(input, bytes(fields[2]))
            } else {
                trigonometric(operations[operation], input)
            };
            assert_eq!(actual, bytes(fields[3]), "fixture {index}");
        }
    }
}
