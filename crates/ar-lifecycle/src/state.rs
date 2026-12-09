//! The states of an item and the moves between them.

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ItemState {
    /// In the catalogue, no file, nobody is asking for it.
    NotOnDisk,
    /// Someone asked for it; a search or a retry is due.
    Wanted,
    Downloading,
    OnDisk,
    /// On disk, watched by its requester, waiting out the delete delay.
    Watched,
    /// The file was removed after watching. Metadata and history remain.
    Deleted,
    /// No release could be found or fetched; AlphaReign keeps retrying.
    Unavailable,
}

impl ItemState {
    pub const ALL: [ItemState; 7] = [
        Self::NotOnDisk,
        Self::Wanted,
        Self::Downloading,
        Self::OnDisk,
        Self::Watched,
        Self::Deleted,
        Self::Unavailable,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::NotOnDisk => "not_on_disk",
            Self::Wanted => "wanted",
            Self::Downloading => "downloading",
            Self::OnDisk => "on_disk",
            Self::Watched => "watched",
            Self::Deleted => "deleted",
            Self::Unavailable => "unavailable",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|state| state.as_str() == s)
    }

    /// Whether the rules allow a move from this state to `to`.
    pub fn can_become(self, to: Self) -> bool {
        use ItemState::*;
        matches!(
            (self, to),
            // A request makes an item wanted, also after its file was deleted.
            (NotOnDisk | Deleted | Unavailable, Wanted)
            // A release was grabbed, or nothing could be found.
            | (Wanted, Downloading | Unavailable)
            // The request was cancelled.
            | (Wanted | Downloading | Unavailable, NotOnDisk)
            // The download was imported, failed and goes back to searching, or cannot be completed.
            | (Downloading, OnDisk | Wanted | Unavailable)
            // A file that was already there was found and imported.
            | (NotOnDisk | Wanted | Deleted | Unavailable, OnDisk)
            // The requester watched it, or the mark was taken back.
            | (OnDisk, Watched)
            | (Watched, OnDisk)
            // The delete delay passed, or an admin removed the file.
            | (Watched | OnDisk, Deleted)
            // The file vanished from disk.
            | (OnDisk | Watched, NotOnDisk)
        )
    }
}

#[cfg(test)]
mod tests {
    use super::ItemState::{self, *};

    #[test]
    fn names_round_trip() {
        for state in ItemState::ALL {
            assert_eq!(ItemState::parse(state.as_str()), Some(state));
        }
        assert_eq!(ItemState::parse("nope"), None);
    }

    #[test]
    fn the_core_loop_is_allowed() {
        for (from, to) in [
            (NotOnDisk, Wanted),
            (Wanted, Downloading),
            (Downloading, OnDisk),
            (OnDisk, Watched),
            (Watched, Deleted),
            (Deleted, Wanted),
        ] {
            assert!(from.can_become(to), "{from:?} -> {to:?}");
        }
    }

    #[test]
    fn nonsense_moves_are_refused() {
        for (from, to) in [
            (NotOnDisk, Downloading),
            (NotOnDisk, Watched),
            (Wanted, Watched),
            (Wanted, Deleted),
            (Downloading, Watched),
            (Downloading, Deleted),
            (Deleted, Watched),
            (Deleted, Downloading),
            (Unavailable, Downloading),
            (Watched, Wanted),
            (OnDisk, Wanted),
        ] {
            assert!(!from.can_become(to), "{from:?} -> {to:?} must be refused");
        }
    }
}
