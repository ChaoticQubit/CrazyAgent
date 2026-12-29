use std::str::FromStr;

const FIELDS_MAX: usize = 128;

/// Why a head or a reply cannot be read.
#[derive(Debug)]
pub struct Malformed;

/// One header field, its name in lower case.
#[derive(Debug, Clone)]
pub struct Field {
    pub name: String,
    pub value: String,
}

impl Field {
    /// A field the proxy writes itself.
    pub fn new(name: &str, value: impl Into<String>) -> Self {
        let field = Self {
            name: name.to_owned(),
            value: value.into(),
        };
        assert!(!field.value.contains(['\r', '\n']));
        field
    }
}

impl FromStr for Field {
    type Err = Malformed;

    /// Reads one line. A folded line, a space before the colon and a control character are
    /// refused, so the server never reads a field other than the one checked here.
    fn from_str(line: &str) -> Result<Self, Malformed> {
        let (name, value) = line.split_once(':').ok_or(Malformed)?;
        let spelled = |at: char| {
            at.is_ascii_alphanumeric()
                || (at.is_ascii_graphic() && !"\"(),/:;<=>?@[\\]{}".contains(at))
        };
        if name.is_empty() || !name.chars().all(spelled) {
            return Err(Malformed);
        }
        if value.chars().any(|at| at.is_control() && at != '\t') {
            return Err(Malformed);
        }
        Ok(Self {
            name: name.to_ascii_lowercase(),
            value: value.trim_matches([' ', '\t']).to_owned(),
        })
    }
}

/// Reads the lines below a start line.
pub fn fields(lines: &str) -> Result<Vec<Field>, Malformed> {
    if lines.is_empty() {
        return Ok(Vec::new());
    }
    let read: Vec<Field> = lines
        .split("\r\n")
        .map(str::parse)
        .collect::<Result<_, _>>()?;
    match read.len() {
        0..=FIELDS_MAX => Ok(read),
        _ => Err(Malformed),
    }
}

/// Writes fields as the lines of a head.
pub fn lines(fields: &[Field]) -> String {
    let line = |field: &Field| format!("{}: {}\r\n", field.name, field.value);
    fields.iter().map(line).collect()
}

/// A request's head, checked whole before anything is decided on it.
#[derive(Debug, Clone)]
pub struct Head {
    pub method: String,
    pub target: String,
    pub version: String,
    pub fields: Vec<Field>,
}

impl FromStr for Head {
    type Err = Malformed;

    /// Reads a head without the blank line that ends it.
    fn from_str(text: &str) -> Result<Self, Malformed> {
        let (start, below) = text.split_once("\r\n").unwrap_or((text, ""));
        let words: Vec<&str> = start.split(' ').collect();
        let &[method, target, version] = words.as_slice() else {
            return Err(Malformed);
        };
        let sound = !method.is_empty()
            && method.chars().all(|at| at.is_ascii_uppercase())
            && target.starts_with('/')
            && target.chars().all(|at| at.is_ascii_graphic() && at != '#')
            && ["HTTP/1.0", "HTTP/1.1"].contains(&version);
        if !sound {
            return Err(Malformed);
        }
        Ok(Self {
            method: method.to_owned(),
            target: target.to_owned(),
            version: version.to_owned(),
            fields: fields(below)?,
        })
    }
}

impl Head {
    /// Every value of a field, named in lower case.
    pub fn all(&self, name: &str) -> Vec<&str> {
        let named = self.fields.iter().filter(|field| field.name == name);
        named.map(|field| field.value.as_str()).collect()
    }

    /// The target's path and query.
    pub fn place(&self) -> (&str, &str) {
        self.target.split_once('?').unwrap_or((&self.target, ""))
    }

    /// Each cookie as sent, `name=value`.
    pub fn cookies(&self) -> impl Iterator<Item = &str> {
        let sent = self.all("cookie").into_iter();
        sent.flat_map(|value| value.split(';').map(str::trim))
    }

    /// The bytes of the head with its blank line.
    pub fn wire(&self) -> Vec<u8> {
        let Self {
            method,
            target,
            version,
            fields,
        } = self;
        format!("{method} {target} {version}\r\n{}\r\n", lines(fields)).into_bytes()
    }
}
