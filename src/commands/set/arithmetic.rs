use crate::shell::Environment;

pub fn evaluate(env: &mut Environment, expression: &str) -> Result<i32, &'static str> {
    let mut parser = Parser {
        input: expression,
        env,
    };
    let result = parser.expression(0)?;
    if !parser.input.trim().is_empty() {
        return Err("Invalid arithmetic expression");
    }
    Ok(result.number)
}

struct Value {
    number: i32,
    variable: Option<String>,
}

impl From<i32> for Value {
    fn from(number: i32) -> Self {
        Self {
            number,
            variable: None,
        }
    }
}

struct Parser<'a, 'b> {
    input: &'a str,
    env: &'b mut Environment,
}

impl Parser<'_, '_> {
    fn token(&mut self, token: &str) -> bool {
        self.input = self.input.trim_start();
        if let Some(rest) = self.input.strip_prefix(token) {
            self.input = rest;
            true
        } else {
            false
        }
    }

    fn expression(&mut self, minimum: u8) -> Result<Value, &'static str> {
        let mut left = self.operand()?;
        loop {
            self.input = self.input.trim_start();
            let Some((op, precedence)) = operator(self.input) else {
                break;
            };
            if precedence < minimum {
                break;
            }
            self.input = &self.input[op.len()..];
            let assign = precedence == 2;
            // Read `A=B=1` as `A=(B=1)` so both variables get the value.
            // For other operators of equal precedence, work from left to right,
            // as in `8-3-1`.
            let right = self.expression(precedence + u8::from(!assign))?.number;
            let verb = if op == "=" {
                ","
            } else {
                op.trim_end_matches('=')
            };
            let number = calculate(verb, left.number, right)?;
            if assign {
                let key = left
                    .variable
                    .take()
                    .ok_or("Expected a variable on the left of assignment")?;
                self.env.insert(key, number.to_string());
            }
            left = number.into();
        }
        Ok(left)
    }

    fn operand(&mut self) -> Result<Value, &'static str> {
        if self.token("(") {
            let result = self.expression(0)?;
            if !self.token(")") {
                return Err("Missing closing parenthesis");
            }
            return Ok(result);
        }
        if let Some(operator @ (b'+' | b'-' | b'!' | b'~')) = self.input.as_bytes().first().copied()
        {
            self.input = &self.input[1..];
            let number = self.operand()?.number;
            return Ok(match operator {
                b'-' => number.wrapping_neg(),
                b'!' => i32::from(number == 0),
                b'~' => !number,
                _ => number,
            }
            .into());
        }
        let length = self
            .input
            .find(|c: char| !c.is_alphanumeric() && c != '_')
            .unwrap_or(self.input.len());
        if length == 0 {
            return Err("Missing arithmetic operand");
        }
        let (text, rest) = self.input.split_at(length);
        self.input = rest;
        if text.starts_with(|c: char| c.is_ascii_digit()) {
            return parse_number(text).map(Value::from).ok_or("Invalid number");
        }
        let mut number = 0;
        let mut variable = text;
        for _ in 0..32 {
            let Some(value) = self.env.get(variable) else {
                break;
            };
            if let Some(value) = parse_number(value) {
                number = value;
                break;
            }
            variable = value;
        }
        Ok(Value {
            number,
            variable: Some(text.into()),
        })
    }
}

fn operator(input: &str) -> Option<(&str, u8)> {
    let (length, precedence) = match input.as_bytes() {
        [b'<', b'<', ..] | [b'>', b'>', ..] => (2, 6),
        [b'+' | b'-', ..] => (1, 7),
        [b'*' | b'/' | b'%', ..] => (1, 8),
        [b'&', ..] => (1, 5),
        [b'^', ..] => (1, 4),
        [b'|', ..] => (1, 3),
        [b'=', ..] => return Some((&input[..1], 2)),
        [b',', ..] => return Some((&input[..1], 1)),
        _ => return None,
    };
    if input.as_bytes().get(length) == Some(&b'=') {
        Some((&input[..length + 1], 2))
    } else {
        Some((&input[..length], precedence))
    }
}

fn parse_number(text: &str) -> Option<i32> {
    if let Some(hex) = text.strip_prefix("0x").or_else(|| text.strip_prefix("0X")) {
        u32::from_str_radix(hex, 16).ok().map(|n| n as i32)
    } else if text.len() > 1 && text.starts_with('0') {
        u32::from_str_radix(text, 8).ok().map(|n| n as i32)
    } else {
        text.parse().ok()
    }
}

fn calculate(op: &str, left: i32, right: i32) -> Result<i32, &'static str> {
    Ok(match op {
        "," => right,
        "+" => left.wrapping_add(right),
        "-" => left.wrapping_sub(right),
        "*" => left.wrapping_mul(right),
        "/" if right != 0 => left.wrapping_div(right),
        "%" if right != 0 => left.wrapping_rem(right),
        "/" | "%" => return Err("Division by zero"),
        "&" => left & right,
        "|" => left | right,
        "^" => left ^ right,
        "<<" => left.wrapping_shl(right as u32),
        ">>" => left.wrapping_shr(right as u32),
        _ => return Err("Invalid arithmetic operator"),
    })
}
