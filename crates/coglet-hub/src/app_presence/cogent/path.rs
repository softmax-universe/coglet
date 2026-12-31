//! Validated Cogent paths returned by Cogora's `/v1/connect/cogent`.

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct CogentPath {
    /// Address returned by `/v1/connect/cogent` (may be a path link, e.g. `/user/<handle>/cogent`).
    pub(super) path: String,
    /// Canonical target path (`real_path`), used for mutations such as `POST :logs` where links are not followed.
    pub(super) real_path: String,
}

impl From<&str> for CogentPath {
    fn from(path: &str) -> Self {
        Self {
            path: path.to_owned(),
            real_path: path.to_owned(),
        }
    }
}

/// `/user/NAME`, and nothing that would lead elsewhere in an address.
pub(super) fn valid_home(path: &str) -> bool {
    path.strip_prefix("/user/").is_some_and(valid_name)
}

/// `/user/NAME/NAME` or `/user/NAME/cogent/NAME`, in the same way.
pub(super) fn valid_cogent(path: &str) -> bool {
    path.rsplit_once('/').is_some_and(|(parent, name)| {
        valid_name(name)
            && (valid_home(parent) || parent.strip_suffix("/cogent").is_some_and(valid_home))
    })
}

pub(super) fn valid_name(name: &str) -> bool {
    !name.is_empty()
        && !name.starts_with('.')
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
}
