//! Expand only JSON strings, once, in the calling CLI's environment.
use super::*;
#[derive(Clone, Default, Serialize, Deserialize)]
pub struct Secrets(Vec<String>);

impl Secrets {
    pub fn remember(&mut self, value: String) {
        if !value.is_empty() && !self.0.contains(&value) {
            self.0.push(value);
            self.0.sort_by_key(|s| std::cmp::Reverse(s.len()));
        }
    }
    pub fn values(&self) -> impl Iterator<Item = &String> {
        self.0.iter()
    }

    pub fn process() -> Self {
        let mut secrets = Self::default();
        for (name, value) in env::vars_os() {
            let name = name.to_string_lossy().to_ascii_uppercase();
            if [
                "PASSWORD",
                "PASSWD",
                "SECRET",
                "TOKEN",
                "API_KEY",
                "APIKEY",
                "PRIVATE_KEY",
                "CREDENTIAL",
                "AUTHORIZATION",
            ]
            .iter()
            .any(|k| name.contains(k))
                || name.ends_with("_PASS")
            {
                secrets.remember(value.to_string_lossy().into_owned());
            }
        }
        secrets
    }
    pub fn mask(&self, raw: &str) -> String {
        self.0
            .iter()
            .fold(raw.to_owned(), |s, v| s.replace(v, "[REDACTED]"))
    }
    pub fn redact(&self, value: &mut Value) {
        match value {
            Value::String(s) => *s = self.mask(s),
            Value::Array(a) => {
                for v in a {
                    self.redact(v)
                }
            }
            Value::Object(o) => {
                for (key, v) in o {
                    // Protocol names and CDP identifiers are never user-entered values.
                    if !matches!(key.as_str(), "action" | "id" | "elements") {
                        self.redact(v)
                    }
                }
            }
            _ => {}
        }
    }
    pub fn expand(
        &mut self,
        value: &mut Value,
        lookup: &impl Fn(&str) -> Option<String>,
    ) -> Result<()> {
        match value {
            Value::Array(a) => {
                for v in a {
                    self.expand(v, lookup)?
                }
            }
            Value::Object(o) => {
                for v in o.values_mut() {
                    self.expand(v, lookup)?
                }
            }
            Value::String(s) => {
                let mut rest = s.as_str();
                let mut out = String::new();
                while let Some((prefix, tail)) = rest.split_once("${") {
                    let (key, after) = tail
                        .split_once('}')
                        .context("unfinished environment template")?;
                    ensure!(
                        !key.is_empty()
                            && key.bytes().enumerate().all(|(i, b)| b == b'_'
                                || b.is_ascii_alphabetic()
                                || (i > 0 && b.is_ascii_digit())),
                        "invalid environment variable name"
                    );
                    let val = lookup(key)
                        .with_context(|| format!("missing environment variable {key}"))?;
                    out.push_str(prefix);
                    out.push_str(&val);
                    self.remember(val);
                    rest = after;
                }
                out.push_str(rest);
                *s = out;
            }
            _ => {}
        }
        Ok(())
    }
}
#[test]
fn strings_only_and_no_recursive_expansion() {
    let mut v = json!([{"value":"prefix ${USER_1} ${PWD}","count":2}]);
    let mut secrets = Secrets::default();
    secrets
        .expand(&mut v, &|k| {
            Some(
                if k == "USER_1" {
                    "abc"
                } else {
                    "abcdef\"\n${USER_1}"
                }
                .into(),
            )
        })
        .unwrap();
    assert_eq!(v[0]["value"], "prefix abc abcdef\"\n${USER_1}");
    secrets.redact(&mut v);
    assert_eq!(
        v,
        json!([{"value":"prefix [REDACTED] [REDACTED]","count":2}])
    );
    assert!(secrets.expand(&mut json!("${UNKNOWN}"), &|_| None).is_err());
}
