//! What a part answers the robot that asks it something, and whom or what a name the robot gives names there.

use crate::base::text::to_folded;
use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;

/// What the model is told, and what a draft or a call opens where its name found one.
#[derive(Clone, PartialEq, Eq)]
pub struct Reply<T> {
    pub told: String,
    pub found: Option<T>,
}

// Other people's words are told by no log.
impl<T> core::fmt::Debug for Reply<T> {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("Reply").field("found", &self.found.is_some()).finish_non_exhaustive()
    }
}

impl<T> Reply<T> {
    /// An answer in words alone.
    pub const fn told(told: String) -> Reply<T> {
        Reply { told, found: None }
    }

    /// The same answer, with what it found as `to` makes it.
    pub fn map<U>(self, to: impl FnOnce(T) -> U) -> Reply<U> {
        Reply { told: self.told, found: self.found.map(to) }
    }
}

// The one a name names among those listed, each by one name or by several, names compared as the hand's search compares them: the one of that name, else the one alone whose name holds it; why none, where none, told as `none`, or several do, each told by the first of its names.
pub(super) fn pick<T: Clone + PartialEq>(
    listed: &[(T, String)],
    name: &str,
    none: &str,
) -> Result<(T, String), String> {
    let wanted = to_folded(name.trim());
    let of = |is_named: &dyn Fn(&str) -> bool| {
        let mut found: Vec<&(T, String)> = Vec::new();
        for one in listed.iter().filter(|(_, held)| is_named(&to_folded(held))) {
            if found.iter().all(|earlier| earlier.0 != one.0) {
                found.push(one);
            }
        }
        found
    };
    let same = of(&|held| held == wanted);
    let holding = of(&|held| !wanted.is_empty() && held.contains(&wanted));
    match (same.as_slice(), holding.as_slice()) {
        ([found], _) | ([], [found]) => Ok((*found).clone()),
        ([], []) => Err(String::from(none)),
        ([], several) | (several, _) => {
            let first_of = |one: &T| listed.iter().find(|(held, _)| held == one).map(|(_, name)| name.as_str());
            let names: Vec<&str> = several.iter().filter_map(|(one, _)| first_of(one)).collect();
            Err(format!("{} are named so: {}. Ask the user which one is meant.", names.len(), names.join("; ")))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn named_by_any_of_its_names() {
        let listed =
            [(1, "Deploy Agent"), (1, "deployer"), (2, "Deploy Desk"), (2, "desk")].map(|(at, name)| (at, name.into()));
        let picked = |name: &str| pick(&listed, name, "Nobody.").map(|found| found.0);
        assert_eq!((picked("DEPLOYER"), picked("desk"), picked("agent")), (Ok(1), Ok(2), Ok(1)));
        let several = "2 are named so: Deploy Agent; Deploy Desk. Ask the user which one is meant.";
        assert_eq!((picked("deploy"), picked("kay")), (Err(several.into()), Err("Nobody.".into())));
        assert_eq!(picked(" "), Err("Nobody.".into()));
        let same = [(1, "Kay (@kay1)"), (1, "Kay"), (2, "Kay (@kay2)"), (2, "Kay")].map(|(at, name)| (at, name.into()));
        let told = "2 are named so: Kay (@kay1); Kay (@kay2). Ask the user which one is meant.";
        assert_eq!(pick(&same, "kay", "Nobody."), Err(told.into()), "each by the first of its names");
    }
}
