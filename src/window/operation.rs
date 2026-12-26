//! Coordination for asynchronous source-media operations.
//!
//! `fileops` performs persistent writes. This module owns the identity and
//! applicability rules that decide whether a late result may also update the
//! active Navigation set or displayed media.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use crate::folder::{Destination, FileSnapshot, Navigation, NavigationSetId};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
struct OperationId(u64);

#[derive(Debug, Clone, PartialEq, Eq)]
struct Context {
    id: OperationId,
    path: PathBuf,
    set: NavigationSetId,
    media_generation: u64,
}

impl Context {
    fn matches_set(&self, navigation: &Navigation) -> bool {
        navigation.set_id() == Some(self.set)
    }

    fn matches_media(&self, navigation: &Navigation) -> bool {
        self.matches_set(navigation)
            && navigation.generation() == self.media_generation
            && navigation.current_path() == Some(self.path.as_path())
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct TrashToken(Context);

impl TrashToken {
    pub(super) fn path(&self) -> &Path {
        &self.0.path
    }

    pub(super) fn set(&self) -> NavigationSetId {
        self.0.set
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct SaveToken {
    context: Context,
    rotation: u8,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct UndoId(OperationId);

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct UndoToken {
    id: OperationId,
    path: PathBuf,
    set: NavigationSetId,
    return_generation: Option<u64>,
    receipt: crate::fileops::TrashedFile,
}

impl UndoToken {
    pub(super) fn path(&self) -> &Path {
        &self.path
    }

    pub(super) fn receipt(&self) -> &crate::fileops::TrashedFile {
        &self.receipt
    }
}

#[derive(Debug)]
struct PendingTrash {
    context: Context,
    return_generation: Option<u64>,
}

#[derive(Debug, Clone)]
struct UndoOffer {
    token: UndoToken,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum UndoDisposition {
    Offered(UndoId),
    Unavailable,
    NewerOfferPreserved,
    OperationSuperseded,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum UndoEffect {
    Detached,
    Reconciled(Option<Destination>),
}

#[derive(Debug, Default)]
pub(super) struct Coordinator {
    next: u64,
    trash: HashMap<OperationId, PendingTrash>,
    undo: Option<UndoOffer>,
    undo_in_flight: Option<UndoToken>,
    save: Option<SaveToken>,
}

impl Coordinator {
    fn context(&mut self, navigation: &Navigation, path: &Path) -> Option<Context> {
        let set = navigation.set_id()?;
        if navigation.current_path() != Some(path) {
            return None;
        }
        self.next = self.next.wrapping_add(1);
        Some(Context {
            id: OperationId(self.next),
            path: path.to_path_buf(),
            set,
            media_generation: navigation.generation(),
        })
    }

    pub(super) fn start_trash(
        &mut self,
        navigation: &Navigation,
        path: &Path,
    ) -> Option<TrashToken> {
        // Keep background GIO work bounded even if the user navigates while
        // Trash is pending. One operation is sufficient for the interactive
        // action and keeps completion/Undo ordering straightforward.
        if !self.trash.is_empty()
            || self.undo_in_flight.is_some()
            || self
                .save
                .as_ref()
                .is_some_and(|token| token.context.path == path)
        {
            return None;
        }
        let context = self.context(navigation, path)?;
        let token = TrashToken(context.clone());
        self.trash.insert(
            context.id,
            PendingTrash {
                context,
                return_generation: None,
            },
        );
        Some(token)
    }

    pub(super) fn is_trashing(&self, path: &Path) -> bool {
        self.trash
            .values()
            .any(|pending| pending.context.path == path)
    }

    pub(super) fn trash_applies(&self, token: &TrashToken, navigation: &Navigation) -> bool {
        self.trash.contains_key(&token.0.id) && token.0.matches_set(navigation)
    }

    /// Record the final media generation after a matching removal has also
    /// been presented. This works whether the monitor or operation result
    /// observes the removal first.
    pub(super) fn observe_removal(
        &mut self,
        set: NavigationSetId,
        path: &Path,
        before_generation: u64,
        after_generation: u64,
        removed_current: bool,
    ) {
        if !removed_current {
            return;
        }
        for pending in self.trash.values_mut() {
            if pending.context.set == set
                && pending.context.path == path
                && pending.context.media_generation == before_generation
            {
                pending.return_generation = Some(after_generation);
            }
        }
    }

    #[cfg(test)]
    pub(super) fn finish_test_trash(&mut self, token: TrashToken) -> UndoDisposition {
        let receipt = crate::fileops::TrashedFile::test_receipt(token.path());
        self.finish_trash(token, Some(receipt))
    }

    pub(super) fn trash_failure_applies(
        &self,
        token: &TrashToken,
        navigation: &Navigation,
    ) -> bool {
        self.trash.contains_key(&token.0.id) && token.0.matches_media(navigation)
    }

    pub(super) fn finish_trash(
        &mut self,
        token: TrashToken,
        receipt: Option<crate::fileops::TrashedFile>,
    ) -> UndoDisposition {
        let Some(pending) = self.trash.remove(&token.0.id) else {
            return UndoDisposition::OperationSuperseded;
        };
        if self
            .undo
            .as_ref()
            .is_some_and(|current| current.token.id > pending.context.id)
        {
            return UndoDisposition::NewerOfferPreserved;
        }
        let Some(receipt) = receipt else {
            self.undo = None;
            return UndoDisposition::Unavailable;
        };
        let undo = UndoToken {
            id: pending.context.id,
            path: pending.context.path,
            set: pending.context.set,
            return_generation: pending.return_generation,
            receipt,
        };
        let id = UndoId(undo.id);
        self.undo = Some(UndoOffer { token: undo });
        UndoDisposition::Offered(id)
    }

    pub(super) fn cancel_trash(&mut self, token: &TrashToken) {
        self.trash.remove(&token.0.id);
    }

    pub(super) fn has_undo(&self) -> bool {
        self.undo.is_some()
    }

    pub(super) fn expire_undo(&mut self, id: UndoId) -> bool {
        if self
            .undo
            .as_ref()
            .is_some_and(|offer| offer.token.id == id.0)
        {
            self.undo = None;
            true
        } else {
            false
        }
    }

    pub(super) fn begin_undo(&mut self) -> Option<UndoToken> {
        if self.undo_in_flight.is_some() {
            return None;
        }
        let token = self.undo.take()?.token;
        self.undo_in_flight = Some(token.clone());
        Some(token)
    }

    /// Reconcile a successful restore with the originating Navigation set.
    /// The entry is inserted (or deduplicated) whenever that set is active,
    /// but it is presented only if the user has not navigated since Trash.
    pub(super) fn finish_undo(
        &mut self,
        token: &UndoToken,
        snapshot: FileSnapshot,
        navigation: &mut Navigation,
    ) -> UndoEffect {
        if self.undo_in_flight.as_ref() != Some(token) {
            return UndoEffect::Detached;
        }
        self.undo_in_flight = None;
        if snapshot.path() != token.path || navigation.set_id() != Some(token.set) {
            return UndoEffect::Detached;
        }
        let may_present = token.return_generation == Some(navigation.generation());
        let index = navigation
            .insert(snapshot)
            .or_else(|| navigation.index_of(&token.path));
        let destination = if may_present {
            index.and_then(|index| navigation.select(index))
        } else {
            None
        };
        UndoEffect::Reconciled(destination)
    }

    pub(super) fn cancel_undo(&mut self, token: &UndoToken) {
        if self.undo_in_flight.as_ref() == Some(token) {
            self.undo_in_flight = None;
        }
    }

    pub(super) fn start_save(
        &mut self,
        navigation: &Navigation,
        path: &Path,
        rotation: u8,
    ) -> Option<SaveToken> {
        if self.save.is_some()
            || self.undo_in_flight.is_some()
            || self
                .trash
                .values()
                .any(|pending| pending.context.path == path)
        {
            return None;
        }
        let token = SaveToken {
            context: self.context(navigation, path)?,
            rotation,
        };
        self.save = Some(token.clone());
        Some(token)
    }

    pub(super) fn is_saving(&self) -> bool {
        self.save.is_some()
    }

    /// Returns the captured quarter-turn rotation for the active save when the
    /// current navigation destination points to the same set and path.
    ///
    /// Intentionally ignores `media_generation` so a monitor refresh or
    /// reselecting the same file keeps showing saving feedback while the write
    /// is in flight; `finish_save` still enforces the exact generation before
    /// reloading the view.
    pub(super) fn saving_rotation(&self, navigation: &Navigation) -> Option<u8> {
        let save = self.save.as_ref()?;
        let matches_current = save.context.matches_set(navigation)
            && navigation.current_path() == Some(save.context.path.as_path());
        matches_current.then_some(save.rotation)
    }

    /// Finish the matching save and return the exact destination that may be
    /// reloaded. A stale save still changed its captured path on disk, but it
    /// cannot reload whichever media is current now.
    pub(super) fn finish_save(
        &mut self,
        token: &SaveToken,
        navigation: &Navigation,
    ) -> Option<Destination> {
        if self.save.as_ref() != Some(token) {
            return None;
        }
        self.save = None;
        token
            .context
            .matches_media(navigation)
            .then(|| navigation.current_destination())
            .flatten()
    }

    pub(super) fn cancel_save(&mut self, token: &SaveToken) {
        if self.save.as_ref() == Some(token) {
            self.save = None;
        }
    }

    pub(super) fn clear(&mut self) {
        self.trash.clear();
        self.undo = None;
        self.undo_in_flight = None;
        self.save = None;
    }
}
