//! Digital-only net levels: strong drivers dominate weak pulls; ambiguity is explicit.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Drive {
    HighZ,
    Low,
    High,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Pull {
    None,
    Up,
    Down,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Level {
    Low,
    High,
    Floating,
    Conflict,
}

impl Level {
    pub fn as_bool(self) -> Option<bool> {
        match self {
            Self::Low => Some(false),
            Self::High => Some(true),
            Self::Floating | Self::Conflict => None,
        }
    }
}

pub fn resolve(drives: &[Drive], pulls: &[Pull]) -> Level {
    match (drives.contains(&Drive::Low), drives.contains(&Drive::High)) {
        (true, true) => Level::Conflict,
        (true, false) => Level::Low,
        (false, true) => Level::High,
        (false, false) => match (pulls.contains(&Pull::Down), pulls.contains(&Pull::Up)) {
            (true, true) => Level::Conflict,
            (true, false) => Level::Low,
            (false, true) => Level::High,
            (false, false) => Level::Floating,
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn released_nets_resolve_weak_pulls_and_preserve_unknowns() {
        for drives in [vec![], vec![Drive::HighZ, Drive::HighZ]] {
            for (pulls, expected) in [
                (vec![], Level::Floating),
                (vec![Pull::None], Level::Floating),
                (vec![Pull::None, Pull::Up, Pull::Up], Level::High),
                (vec![Pull::Down, Pull::None], Level::Low),
                (vec![Pull::Up, Pull::Down], Level::Conflict),
            ] {
                assert_eq!(resolve(&drives, &pulls), expected);
            }
        }
        assert_eq!(Level::Low.as_bool(), Some(false));
        assert_eq!(Level::High.as_bool(), Some(true));
        assert_eq!(Level::Floating.as_bool(), None);
        assert_eq!(Level::Conflict.as_bool(), None);
    }

    #[test]
    fn strong_drivers_dominate_pulls_but_opposed_drives_conflict() {
        for pulls in [
            vec![],
            vec![Pull::Up],
            vec![Pull::Down],
            vec![Pull::Up, Pull::Down],
        ] {
            assert_eq!(resolve(&[Drive::HighZ, Drive::Low], &pulls), Level::Low);
            assert_eq!(resolve(&[Drive::High, Drive::HighZ], &pulls), Level::High);
            assert_eq!(resolve(&[Drive::High, Drive::Low], &pulls), Level::Conflict);
        }
    }
}
