//! Shared Equalizer APO engine used by the Linux simulator and the Windows host.

pub mod audio_service;
pub mod config;
pub mod logging;
pub mod registry;
pub mod sim;
pub mod wizard;

pub use audio_service::{
    apply_with_rollback, recover_from_journal, AudioError, AudioServiceRestarter,
};
pub use config::{atomic_write_config, parse_config, serialize_config, Band, BandMode, EqConfig};
pub use registry::{
    ApoMode, ApoRegistryBackend, DeviceFlow, FxPropertiesSnapshot, TroubleshootingFlags,
};
pub use sim::{Fault, Fixture, SimEngine};
pub use wizard::AutoWizard;

/// Maximum array/object nesting accepted by the JSON parser.
pub const MAX_JSON_DEPTH: usize = 32;

/// Compact JSON value used because Linux builds stay on the standard library.
pub mod json {
    use std::collections::BTreeMap;

    /// JSON tree with object keys kept sorted for stable snapshots.
    #[derive(Clone, Debug, PartialEq)]
    pub enum Json {
        Null,
        Bool(bool),
        Num(f64),
        Str(String),
        Arr(Vec<Json>),
        Obj(BTreeMap<String, Json>),
    }

    impl Json {
        pub fn obj() -> Self {
            Json::Obj(BTreeMap::new())
        }

        pub fn as_obj(&self) -> Option<&BTreeMap<String, Json>> {
            match self {
                Json::Obj(map) => Some(map),
                _ => None,
            }
        }

        pub fn as_obj_mut(&mut self) -> Option<&mut BTreeMap<String, Json>> {
            match self {
                Json::Obj(map) => Some(map),
                _ => None,
            }
        }

        pub fn as_str(&self) -> Option<&str> {
            match self {
                Json::Str(s) => Some(s),
                _ => None,
            }
        }

        pub fn as_bool(&self) -> Option<bool> {
            match self {
                Json::Bool(v) => Some(*v),
                _ => None,
            }
        }

        pub fn as_f64(&self) -> Option<f64> {
            match self {
                Json::Num(v) => Some(*v),
                _ => None,
            }
        }

        pub fn as_arr(&self) -> Option<&[Json]> {
            match self {
                Json::Arr(v) => Some(v),
                _ => None,
            }
        }

        pub fn get(&self, key: &str) -> Option<&Json> {
            self.as_obj()?.get(key)
        }

        pub fn stringify(&self) -> String {
            let mut out = String::new();
            write_json(self, &mut out);
            out
        }
    }

    /// Parse a JSON document. Trailing junk is rejected.
    pub fn parse(input: &str) -> Result<Json, String> {
        let mut p = Parser {
            bytes: input.as_bytes(),
            i: 0,
            depth: 0,
        };
        p.skip_ws();
        let value = p.value()?;
        p.skip_ws();
        if p.i != p.bytes.len() {
            return Err("trailing JSON data".into());
        }
        Ok(value)
    }

    struct Parser<'a> {
        bytes: &'a [u8],
        i: usize,
        depth: usize,
    }

    impl<'a> Parser<'a> {
        fn skip_ws(&mut self) {
            while matches!(self.bytes.get(self.i), Some(b' ' | b'\n' | b'\r' | b'\t')) {
                self.i += 1;
            }
        }

        fn peek(&self) -> Option<u8> {
            self.bytes.get(self.i).copied()
        }

        fn bump(&mut self) -> Option<u8> {
            let b = self.peek()?;
            self.i += 1;
            Some(b)
        }

        fn value(&mut self) -> Result<Json, String> {
            self.skip_ws();
            match self.peek() {
                Some(b'n') => self.literal(b"null", Json::Null),
                Some(b't') => self.literal(b"true", Json::Bool(true)),
                Some(b'f') => self.literal(b"false", Json::Bool(false)),
                Some(b'"') => Ok(Json::Str(self.string()?)),
                Some(b'[') => self.array(),
                Some(b'{') => self.object(),
                Some(b'-' | b'0'..=b'9') => self.number(),
                _ => Err("invalid JSON value".into()),
            }
        }

        fn literal(&mut self, lit: &[u8], value: Json) -> Result<Json, String> {
            if self.bytes.get(self.i..self.i + lit.len()) == Some(lit) {
                self.i += lit.len();
                Ok(value)
            } else {
                Err("invalid JSON literal".into())
            }
        }

        fn string(&mut self) -> Result<String, String> {
            if self.bump() != Some(b'"') {
                return Err("expected string".into());
            }
            let mut out = String::new();
            loop {
                match self.bump() {
                    Some(b'"') => return Ok(out),
                    Some(b'\\') => match self.bump() {
                        Some(b'"') => out.push('"'),
                        Some(b'\\') => out.push('\\'),
                        Some(b'/') => out.push('/'),
                        Some(b'b') => out.push('\u{0008}'),
                        Some(b'f') => out.push('\u{000c}'),
                        Some(b'n') => out.push('\n'),
                        Some(b'r') => out.push('\r'),
                        Some(b't') => out.push('\t'),
                        Some(b'u') => {
                            let hex = self
                                .bytes
                                .get(self.i..self.i + 4)
                                .ok_or_else(|| "bad unicode escape".to_string())?;
                            let hex = std::str::from_utf8(hex).map_err(|_| "bad unicode escape")?;
                            let code = u16::from_str_radix(hex, 16)
                                .map_err(|_| "bad unicode escape".to_string())?;
                            out.push(char::from_u32(code as u32).unwrap_or('\u{fffd}'));
                            self.i += 4;
                        }
                        _ => return Err("bad escape".into()),
                    },
                    Some(b) if b < 0x20 => return Err("control character in string".into()),
                    Some(b) => {
                        let start = self.i - 1;
                        let width = utf8_width(b).ok_or_else(|| "invalid utf-8".to_string())?;
                        let slice = self
                            .bytes
                            .get(start..start + width)
                            .ok_or_else(|| "invalid utf-8".to_string())?;
                        out.push_str(std::str::from_utf8(slice).map_err(|_| "invalid utf-8")?);
                        self.i = start + width;
                    }
                    None => return Err("unterminated string".into()),
                }
            }
        }

        fn number(&mut self) -> Result<Json, String> {
            let start = self.i;
            if self.peek() == Some(b'-') {
                self.i += 1;
            }
            while matches!(self.peek(), Some(b'0'..=b'9')) {
                self.i += 1;
            }
            if self.peek() == Some(b'.') {
                self.i += 1;
                while matches!(self.peek(), Some(b'0'..=b'9')) {
                    self.i += 1;
                }
            }
            if matches!(self.peek(), Some(b'e' | b'E')) {
                self.i += 1;
                if matches!(self.peek(), Some(b'+' | b'-')) {
                    self.i += 1;
                }
                while matches!(self.peek(), Some(b'0'..=b'9')) {
                    self.i += 1;
                }
            }
            let text = std::str::from_utf8(&self.bytes[start..self.i]).map_err(|_| "bad number")?;
            let value: f64 = text.parse().map_err(|_| "bad number".to_string())?;
            if !value.is_finite() {
                return Err("non-finite number".into());
            }
            Ok(Json::Num(value))
        }

        fn enter(&mut self) -> Result<(), String> {
            self.depth += 1;
            if self.depth > crate::MAX_JSON_DEPTH {
                return Err("JSON nesting is too deep".into());
            }
            Ok(())
        }

        fn array(&mut self) -> Result<Json, String> {
            self.enter()?;
            self.bump();
            let mut items = Vec::new();
            self.skip_ws();
            if self.peek() == Some(b']') {
                self.bump();
                self.depth -= 1;
                return Ok(Json::Arr(items));
            }
            loop {
                items.push(self.value()?);
                self.skip_ws();
                match self.bump() {
                    Some(b',') => continue,
                    Some(b']') => {
                        self.depth -= 1;
                        return Ok(Json::Arr(items));
                    }
                    _ => return Err("expected comma or array end".into()),
                }
            }
        }

        fn object(&mut self) -> Result<Json, String> {
            self.enter()?;
            self.bump();
            let mut map = BTreeMap::new();
            self.skip_ws();
            if self.peek() == Some(b'}') {
                self.bump();
                self.depth -= 1;
                return Ok(Json::Obj(map));
            }
            loop {
                self.skip_ws();
                let key = self.string()?;
                self.skip_ws();
                if self.bump() != Some(b':') {
                    return Err("expected colon".into());
                }
                let value = self.value()?;
                map.insert(key, value);
                self.skip_ws();
                match self.bump() {
                    Some(b',') => continue,
                    Some(b'}') => {
                        self.depth -= 1;
                        return Ok(Json::Obj(map));
                    }
                    _ => return Err("expected comma or object end".into()),
                }
            }
        }
    }

    fn utf8_width(b: u8) -> Option<usize> {
        if b < 0x80 {
            Some(1)
        } else if b & 0xe0 == 0xc0 {
            Some(2)
        } else if b & 0xf0 == 0xe0 {
            Some(3)
        } else if b & 0xf8 == 0xf0 {
            Some(4)
        } else {
            None
        }
    }

    fn write_json(value: &Json, out: &mut String) {
        match value {
            Json::Null => out.push_str("null"),
            Json::Bool(true) => out.push_str("true"),
            Json::Bool(false) => out.push_str("false"),
            Json::Num(n) => {
                if n.fract() == 0.0 && n.abs() < 1e15 {
                    out.push_str(&format!("{}", *n as i64));
                } else {
                    out.push_str(&format!("{}", n));
                }
            }
            Json::Str(s) => write_string(s, out),
            Json::Arr(items) => {
                out.push('[');
                for (i, item) in items.iter().enumerate() {
                    if i > 0 {
                        out.push(',');
                    }
                    write_json(item, out);
                }
                out.push(']');
            }
            Json::Obj(map) => {
                out.push('{');
                for (i, (k, v)) in map.iter().enumerate() {
                    if i > 0 {
                        out.push(',');
                    }
                    write_string(k, out);
                    out.push(':');
                    write_json(v, out);
                }
                out.push('}');
            }
        }
    }

    fn write_string(s: &str, out: &mut String) {
        out.push('"');
        for c in s.chars() {
            match c {
                '"' => out.push_str("\\\""),
                '\\' => out.push_str("\\\\"),
                '\n' => out.push_str("\\n"),
                '\r' => out.push_str("\\r"),
                '\t' => out.push_str("\\t"),
                c if c.is_control() => out.push_str(&format!("\\u{:04x}", c as u32)),
                c => out.push(c),
            }
        }
        out.push('"');
    }

    pub fn s(value: &str) -> Json {
        Json::Str(value.to_string())
    }

    pub fn n(value: f64) -> Json {
        Json::Num(value)
    }

    pub fn b(value: bool) -> Json {
        Json::Bool(value)
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn parse_rejects_nesting_deeper_than_32() {
            let mut deep = String::from("{\"x\":");
            deep.push_str(&"[".repeat(32));
            deep.push_str(&"]".repeat(32));
            deep.push('}');
            assert!(parse(&deep).is_err());
            let mut ok = String::from("{\"x\":");
            ok.push_str(&"[".repeat(31));
            ok.push_str(&"]".repeat(31));
            ok.push('}');
            assert!(parse(&ok).is_ok());
        }
    }
}
