use std::collections::BTreeSet;
use std::fmt;
use std::ops::{BitAnd, BitOr, BitOrAssign};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Privilege {
    Read,
    Create,
    Update,
    Delete,
    Execute,
    Approve,
    Reject,
    Import,
    Export,
    Print,
}

impl Privilege {
    pub const ALL: [Privilege; 10] = [
        Privilege::Read,
        Privilege::Create,
        Privilege::Update,
        Privilege::Delete,
        Privilege::Execute,
        Privilege::Approve,
        Privilege::Reject,
        Privilege::Import,
        Privilege::Export,
        Privilege::Print,
    ];

    pub const fn flag(self) -> PrivilegeFlags {
        PrivilegeFlags(1 << self as u32)
    }

    pub const fn name(self) -> &'static str {
        match self {
            Privilege::Read => "READ",
            Privilege::Create => "CREATE",
            Privilege::Update => "UPDATE",
            Privilege::Delete => "DELETE",
            Privilege::Execute => "EXECUTE",
            Privilege::Approve => "APPROVE",
            Privilege::Reject => "REJECT",
            Privilege::Import => "IMPORT",
            Privilege::Export => "EXPORT",
            Privilege::Print => "PRINT",
        }
    }

    pub const fn key(self) -> &'static str {
        match self {
            Privilege::Read => "read",
            Privilege::Create => "create",
            Privilege::Update => "update",
            Privilege::Delete => "delete",
            Privilege::Execute => "execute",
            Privilege::Approve => "approve",
            Privilege::Reject => "reject",
            Privilege::Import => "import",
            Privilege::Export => "export",
            Privilege::Print => "print",
        }
    }

    pub fn from_name(name: &str) -> Option<Privilege> {
        Self::ALL
            .into_iter()
            .find(|p| p.name().eq_ignore_ascii_case(name))
    }
}

impl fmt::Display for Privilege {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.name())
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Hash, Default, PartialOrd, Ord)]
pub struct PrivilegeFlags(u64);

impl PrivilegeFlags {
    pub const NONE: PrivilegeFlags = PrivilegeFlags(0);
    pub const READ: PrivilegeFlags = Privilege::Read.flag();
    pub const CREATE: PrivilegeFlags = Privilege::Create.flag();
    pub const UPDATE: PrivilegeFlags = Privilege::Update.flag();
    pub const DELETE: PrivilegeFlags = Privilege::Delete.flag();
    pub const EXECUTE: PrivilegeFlags = Privilege::Execute.flag();
    pub const APPROVE: PrivilegeFlags = Privilege::Approve.flag();
    pub const REJECT: PrivilegeFlags = Privilege::Reject.flag();
    pub const IMPORT: PrivilegeFlags = Privilege::Import.flag();
    pub const EXPORT: PrivilegeFlags = Privilege::Export.flag();
    pub const PRINT: PrivilegeFlags = Privilege::Print.flag();
    pub const WRITE: PrivilegeFlags = Self::CREATE.union(Self::UPDATE).union(Self::DELETE);
    pub const ALL: PrivilegeFlags = PrivilegeFlags((1 << Privilege::ALL.len()) - 1);

    pub const fn from_bits(bits: u64) -> Option<PrivilegeFlags> {
        if bits & !Self::ALL.0 == 0 {
            Some(PrivilegeFlags(bits))
        } else {
            None
        }
    }

    pub const fn from_bits_truncate(bits: u64) -> PrivilegeFlags {
        PrivilegeFlags(bits & Self::ALL.0)
    }

    pub const fn bits(self) -> u64 {
        self.0
    }

    pub const fn is_empty(self) -> bool {
        self.0 == 0
    }

    pub const fn contains(self, other: PrivilegeFlags) -> bool {
        self.0 & other.0 == other.0
    }

    pub const fn intersects(self, other: PrivilegeFlags) -> bool {
        self.0 & other.0 != 0
    }

    pub const fn union(self, other: PrivilegeFlags) -> PrivilegeFlags {
        PrivilegeFlags(self.0 | other.0)
    }

    pub const fn intersection(self, other: PrivilegeFlags) -> PrivilegeFlags {
        PrivilegeFlags(self.0 & other.0)
    }

    pub const fn difference(self, other: PrivilegeFlags) -> PrivilegeFlags {
        PrivilegeFlags(self.0 & !other.0)
    }

    pub fn iter(self) -> impl Iterator<Item = Privilege> {
        Privilege::ALL
            .into_iter()
            .filter(move |p| self.contains(p.flag()))
    }
}

impl fmt::Debug for PrivilegeFlags {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "PrivilegeFlags({self})")
    }
}

impl fmt::Display for PrivilegeFlags {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.is_empty() {
            return f.write_str("NONE");
        }
        let names: Vec<&str> = self.iter().map(Privilege::name).collect();
        f.write_str(&names.join(" | "))
    }
}

impl From<Privilege> for PrivilegeFlags {
    fn from(privilege: Privilege) -> Self {
        privilege.flag()
    }
}

impl BitOr for PrivilegeFlags {
    type Output = PrivilegeFlags;

    fn bitor(self, rhs: PrivilegeFlags) -> PrivilegeFlags {
        self.union(rhs)
    }
}

impl BitOr<Privilege> for PrivilegeFlags {
    type Output = PrivilegeFlags;

    fn bitor(self, rhs: Privilege) -> PrivilegeFlags {
        self.union(rhs.flag())
    }
}

impl BitOr for Privilege {
    type Output = PrivilegeFlags;

    fn bitor(self, rhs: Privilege) -> PrivilegeFlags {
        self.flag().union(rhs.flag())
    }
}

impl BitOr<PrivilegeFlags> for Privilege {
    type Output = PrivilegeFlags;

    fn bitor(self, rhs: PrivilegeFlags) -> PrivilegeFlags {
        self.flag().union(rhs)
    }
}

impl BitOrAssign for PrivilegeFlags {
    fn bitor_assign(&mut self, rhs: PrivilegeFlags) {
        self.0 |= rhs.0;
    }
}

impl BitAnd for PrivilegeFlags {
    type Output = PrivilegeFlags;

    fn bitand(self, rhs: PrivilegeFlags) -> PrivilegeFlags {
        self.intersection(rhs)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum PrivilegeMatch {
    All,
    Any,
}

impl PrivilegeMatch {
    pub const fn name(self) -> &'static str {
        match self {
            PrivilegeMatch::All => "all",
            PrivilegeMatch::Any => "any",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct PrivilegeRequirement {
    pub flags: PrivilegeFlags,
    pub custom: &'static [&'static str],
    pub mode: PrivilegeMatch,
    pub inferred: bool,
}

impl PrivilegeRequirement {
    pub const fn all(flags: PrivilegeFlags, custom: &'static [&'static str]) -> Self {
        Self {
            flags,
            custom,
            mode: PrivilegeMatch::All,
            inferred: false,
        }
    }

    pub const fn any(flags: PrivilegeFlags, custom: &'static [&'static str]) -> Self {
        Self {
            flags,
            custom,
            mode: PrivilegeMatch::Any,
            inferred: false,
        }
    }

    #[must_use]
    pub const fn inferred(mut self) -> Self {
        self.inferred = true;
        self
    }

    pub const fn is_empty(&self) -> bool {
        self.flags.is_empty() && self.custom.is_empty()
    }

    pub fn is_satisfied_by(&self, granted: &GrantedPrivileges) -> bool {
        match self.mode {
            PrivilegeMatch::All => {
                granted.flags.contains(self.flags)
                    && self.custom.iter().all(|c| granted.has_custom(c))
            }
            PrivilegeMatch::Any => {
                granted.flags.intersects(self.flags)
                    || self.custom.iter().any(|c| granted.has_custom(c))
            }
        }
    }

    pub fn missing(&self, resource: &str, granted: &GrantedPrivileges) -> Vec<String> {
        let mut missing: Vec<String> = self
            .flags
            .difference(granted.flags)
            .iter()
            .map(|p| scoped_name(resource, p))
            .collect();
        missing.extend(
            self.custom
                .iter()
                .filter(|c| !granted.has_custom(c))
                .map(|c| (*c).to_owned()),
        );
        missing
    }

    pub fn names(&self, resource: &str) -> Vec<String> {
        let mut names: Vec<String> = self
            .flags
            .iter()
            .map(|p| scoped_name(resource, p))
            .collect();
        names.extend(self.custom.iter().map(|c| (*c).to_owned()));
        names
    }
}

impl fmt::Display for PrivilegeRequirement {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let mut parts: Vec<String> = Vec::new();
        if !self.flags.is_empty() {
            parts.push(self.flags.to_string());
        }
        parts.extend(self.custom.iter().map(|c| format!("\"{c}\"")));
        write!(f, "{} = {}", self.mode.name(), parts.join(", "))
    }
}

pub fn scoped_name(resource: &str, privilege: Privilege) -> String {
    format!("{resource}.{}", privilege.key())
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct GrantedPrivileges {
    flags: PrivilegeFlags,
    custom: BTreeSet<String>,
}

impl GrantedPrivileges {
    pub fn new(flags: PrivilegeFlags) -> Self {
        Self {
            flags,
            custom: BTreeSet::new(),
        }
    }

    #[must_use]
    pub fn with_custom(mut self, privilege: impl Into<String>) -> Self {
        self.custom.insert(privilege.into());
        self
    }

    pub fn grant(&mut self, flags: PrivilegeFlags) {
        self.flags |= flags;
    }

    pub fn grant_custom(&mut self, privilege: impl Into<String>) {
        self.custom.insert(privilege.into());
    }

    pub fn flags(&self) -> PrivilegeFlags {
        self.flags
    }

    pub fn custom(&self) -> impl Iterator<Item = &str> {
        self.custom.iter().map(String::as_str)
    }

    pub fn has(&self, flags: PrivilegeFlags) -> bool {
        self.flags.contains(flags)
    }

    pub fn has_custom(&self, privilege: &str) -> bool {
        self.custom.contains(privilege)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct EndpointMetadata {
    pub controller: &'static str,
    pub resource: &'static str,
    pub handler: &'static str,
    pub prefix: &'static str,
    pub path: &'static str,
    pub methods: &'static [&'static str],
    pub privileges: Option<PrivilegeRequirement>,
    pub doc: crate::openapi::OperationDoc,
}

impl EndpointMetadata {
    pub fn route_pattern(&self) -> String {
        crate::routing::join_path(self.prefix, self.path)
    }

    pub fn privileges(&self) -> Option<&PrivilegeRequirement> {
        self.privileges.as_ref()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct InferenceRule {
    pub verbs: &'static [&'static str],
    pub flags: PrivilegeFlags,
}

pub const INFERENCE_RULES: &[InferenceRule] = &[
    InferenceRule {
        verbs: &["get", "list", "search", "find", "count"],
        flags: PrivilegeFlags::READ,
    },
    InferenceRule {
        verbs: &["create", "add", "insert"],
        flags: PrivilegeFlags::CREATE,
    },
    InferenceRule {
        verbs: &["update", "edit", "modify", "patch"],
        flags: PrivilegeFlags::UPDATE,
    },
    InferenceRule {
        verbs: &["delete", "remove"],
        flags: PrivilegeFlags::DELETE,
    },
    InferenceRule {
        verbs: &["write"],
        flags: PrivilegeFlags::WRITE,
    },
    InferenceRule {
        verbs: &["execute", "run"],
        flags: PrivilegeFlags::EXECUTE,
    },
    InferenceRule {
        verbs: &["approve"],
        flags: PrivilegeFlags::APPROVE,
    },
    InferenceRule {
        verbs: &["reject"],
        flags: PrivilegeFlags::REJECT,
    },
    InferenceRule {
        verbs: &["import"],
        flags: PrivilegeFlags::IMPORT,
    },
    InferenceRule {
        verbs: &["export"],
        flags: PrivilegeFlags::EXPORT,
    },
    InferenceRule {
        verbs: &["print"],
        flags: PrivilegeFlags::PRINT,
    },
];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bits_are_stable_and_distinct() {
        let bits: Vec<u64> = Privilege::ALL.iter().map(|p| p.flag().bits()).collect();
        assert_eq!(bits, [1, 2, 4, 8, 16, 32, 64, 128, 256, 512]);
        assert_eq!(PrivilegeFlags::WRITE.bits(), 2 | 4 | 8);
        assert_eq!(PrivilegeFlags::ALL.bits(), 1023);
        assert!(PrivilegeFlags::from_bits(1024).is_none());
    }

    #[test]
    fn displays_names() {
        assert_eq!(
            (PrivilegeFlags::CREATE | PrivilegeFlags::UPDATE).to_string(),
            "CREATE | UPDATE"
        );
        assert_eq!(PrivilegeFlags::NONE.to_string(), "NONE");
    }
}
