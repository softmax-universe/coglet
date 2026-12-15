//! Closed identities for immutable pre-manage records and negative specimens.
//!
//! This is archive vocabulary, NOT a current method catalog or alias table.
//! Parsing identifies original custody only; it grants no admission/disclosure
//! authority. Keep the literal old spellings here, openly, rather than encoding
//! or normalizing historical bytes. See `conformance/fixtures/hub0/README.md` for consumers and provenance.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RetiredMethod {
    CodePush,
    Fetch,
    Refs,
}

impl RetiredMethod {
    /// Identify an exact archived spelling. Current methods are never projected.
    pub fn parse(original: &str) -> Option<Self> {
        match original {
            "hub.git.push" => Some(Self::CodePush),
            "hub.git.fetch" => Some(Self::Fetch),
            "hub.git.refs" => Some(Self::Refs),
            _ => None,
        }
    }

    /// Original wire/storage bytes, never a current management-method alias.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::CodePush => "hub.git.push",
            Self::Fetch => "hub.git.fetch",
            Self::Refs => "hub.git.refs",
        }
    }
}

#[cfg(test)]
mod tests {
    use super::RetiredMethod;

    #[test]
    fn archive_method_identity_is_closed_and_never_projects_current_methods() {
        for method in [
            RetiredMethod::CodePush,
            RetiredMethod::Fetch,
            RetiredMethod::Refs,
        ] {
            assert_eq!(RetiredMethod::parse(method.as_str()), Some(method));
        }
        for method in [
            "manage.patch",
            "manage.tail_log",
            "hub.receipt",
            "debug.write",
            "hub.git.Push",
            "hub.git.push ",
            "hub.git.push\0",
            "",
        ] {
            assert_eq!(RetiredMethod::parse(method), None, "{method:?}");
        }
    }
}
