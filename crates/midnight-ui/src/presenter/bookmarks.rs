//! Durable native/archive/Network hot paths. Persistence uses the existing settings worker.
//! Hot paths of another operating system stay inactive: they keep their identity and
//! numbered slot, opening one only explains why, and they can be removed.
use super::*;

impl Presenter {
    pub fn bookmarks(&self) -> &[Bookmark] {
        &self.preferences.values.bookmarks
    }

    /// Inactive hot paths whose locations belong to another operating system.
    pub fn foreign_hot_paths(&self) -> &[ForeignHotPath] {
        &self.preferences.values.foreign_hot_paths
    }

    fn slot_taken(&self, slot: u8) -> bool {
        self.bookmarks()
            .iter()
            .map(|bookmark| bookmark.slot)
            .chain(self.foreign_hot_paths().iter().map(|path| path.slot))
            .any(|taken| taken == Some(slot))
    }

    fn report_foreign_hot_path(&mut self, path: &ForeignHotPath) {
        let (system, current) = (path.system.name(), PathSystem::CURRENT.name());
        self.desktop.inform(
            "Hot Path not available",
            format!(
                "{}\n\nThis {system} path is kept for {system} and is not available on \
                 {current}. Remove it in Manage Hot Paths when you no longer need it.",
                path.location
            ),
        );
    }

    /// Save the displayed typed location, never parse the visible path text.
    pub fn add_bookmark(
        &mut self,
        pane: PaneId,
        name: String,
        slot: Option<u8>,
        send: &dyn Fn(Command) -> bool,
    ) -> bool {
        if self.panes[pane.index()].network_request {
            self.desktop.inform(
                "Hot Path",
                "Wait for the network location to finish opening before saving it.".into(),
            );
            return false;
        }
        let Some(mut location) = self.capture_bookmark_location(pane, name) else {
            return false;
        };
        location.slot = slot;
        self.add_bookmark_location(location, send)
    }

    pub(crate) fn capture_bookmark_location(&self, pane: PaneId, name: String) -> Option<Bookmark> {
        if self.panes[pane.index()].network_request {
            return None;
        }
        let displayed = &self.panes[pane.index()];
        let network = displayed
            .network
            .as_ref()
            .map(|state| state.address.clone());
        let archive = displayed
            .archive
            .as_ref()
            .map(archives::ArchivePane::saved_address);
        let path = displayed.network.as_ref().map_or_else(
            || {
                archive
                    .as_ref()
                    .and_then(|address| address.container.parent())
                    .unwrap_or_else(|| displayed.display_path())
                    .to_owned()
            },
            |network| network.origin.clone(),
        );
        Some(Bookmark {
            id: BookmarkId(1),
            name,
            path,
            archive,
            network,
            slot: None,
        })
    }

    pub(crate) fn add_bookmark_location(
        &mut self,
        location: Bookmark,
        send: &dyn Fn(Command) -> bool,
    ) -> bool {
        let Bookmark {
            name,
            path,
            archive,
            network,
            slot,
            ..
        } = location;
        if slot.is_some_and(|slot| !(1..=10).contains(&slot)) {
            return false;
        }
        if let Some(existing) = self
            .bookmarks()
            .iter()
            .find(|bookmark| bookmark.matches_location(&path, archive.as_ref(), network.as_ref()))
        {
            let id = existing.id;
            let already = format!("Already in Hot Paths: {}", existing.display_text());
            // Re-adding a freshly opened revision refreshes the locator while
            // keeping its identity, name and existing shortcut.
            if existing.archive != archive || existing.network != network {
                let mut preferences = self.preferences.values.clone();
                if let Some(saved) = preferences
                    .bookmarks
                    .iter_mut()
                    .find(|saved| saved.id == id)
                {
                    saved.archive = archive;
                    saved.network = network;
                }
                self.update_preferences(preferences, send);
            }
            self.desktop.confirm(already);
            return if slot.is_some() {
                self.set_bookmark_slot(id, slot, send)
            } else {
                true
            };
        }
        if self.bookmarks().len() + self.foreign_hot_paths().len() >= MAX_BOOKMARKS {
            self.desktop.report(
                "Hot Path limit reached",
                format!("Up to {MAX_BOOKMARKS} Hot Paths can be saved."),
            );
            return false;
        }
        let Some(id) = self
            .bookmarks()
            .iter()
            .map(|bookmark| bookmark.id.0)
            .chain(self.foreign_hot_paths().iter().map(|path| path.id.0))
            .max()
            .unwrap_or(0)
            .max(self.preferences.bookmark_generation)
            .checked_add(1)
            .map(BookmarkId)
        else {
            return false;
        };
        let bookmark = Bookmark {
            network,
            archive,
            id,
            name,
            path,
            slot: slot.or_else(|| (1..=10).find(|slot| !self.slot_taken(*slot))),
        };
        if let Err(error) = bookmark.validate() {
            self.desktop.report("Cannot save Hot Path", error.into());
            return false;
        }
        let mut preferences = self.preferences.values.clone();
        if let Some(slot) = bookmark.slot {
            let slots = preferences
                .bookmarks
                .iter_mut()
                .map(|previous| &mut previous.slot)
                .chain(
                    preferences
                        .foreign_hot_paths
                        .iter_mut()
                        .map(|path| &mut path.slot),
                );
            for previous in slots {
                if *previous == Some(slot) {
                    *previous = None;
                }
            }
        }
        let label = bookmark.display_text();
        preferences.bookmarks.push(bookmark);
        self.preferences.bookmark_generation = id.0;
        self.update_preferences(preferences, send);
        self.desktop.confirm(format!("Added to Hot Paths: {label}"));
        true
    }

    pub fn open_bookmark(
        &mut self,
        pane: PaneId,
        id: BookmarkId,
        send: &dyn Fn(Command) -> bool,
    ) -> bool {
        let Some(bookmark) = self.bookmarks().iter().find(|bookmark| bookmark.id == id) else {
            let Some(path) = self
                .foreign_hot_paths()
                .iter()
                .find(|path| path.id == id)
                .cloned()
            else {
                return false;
            };
            self.report_foreign_hot_path(&path);
            return true;
        };
        if let Some(address) = bookmark.network.clone() {
            self.open_network_address(pane, bookmark.path.clone(), address, send)
        } else if let Some(address) = bookmark.archive.clone() {
            self.open_archive_address(pane, address, send)
        } else {
            self.navigate(pane, bookmark.path.clone(), None, send)
        }
    }

    pub fn remove_bookmark(&mut self, id: BookmarkId, send: &dyn Fn(Command) -> bool) -> bool {
        let mut preferences = self.preferences.values.clone();
        if let Some(index) = preferences
            .bookmarks
            .iter()
            .position(|bookmark| bookmark.id == id)
        {
            preferences.bookmarks.remove(index);
        } else if let Some(index) = preferences
            .foreign_hot_paths
            .iter()
            .position(|path| path.id == id)
        {
            preferences.foreign_hot_paths.remove(index);
        } else {
            return false;
        }
        self.update_preferences(preferences, send);
        true
    }

    /// Move a saved path one place up (`down` false) or down in its list, which is the
    /// Hot Paths menu's order. This system's paths and another system's inactive ones are
    /// stored apart, so each moves among its own; at either end nothing changes.
    pub fn move_bookmark(
        &mut self,
        id: BookmarkId,
        down: bool,
        send: &dyn Fn(Command) -> bool,
    ) -> bool {
        fn step<T>(items: &mut [T], index: usize, down: bool) -> bool {
            let target = if down {
                index + 1
            } else {
                match index.checked_sub(1) {
                    Some(target) => target,
                    None => return false,
                }
            };
            if target >= items.len() {
                return false;
            }
            items.swap(index, target);
            true
        }
        let mut preferences = self.preferences.values.clone();
        let moved = if let Some(index) = preferences
            .bookmarks
            .iter()
            .position(|bookmark| bookmark.id == id)
        {
            step(&mut preferences.bookmarks, index, down)
        } else if let Some(index) = preferences
            .foreign_hot_paths
            .iter()
            .position(|path| path.id == id)
        {
            step(&mut preferences.foreign_hot_paths, index, down)
        } else {
            return false;
        };
        if moved {
            self.update_preferences(preferences, send);
        }
        moved
    }

    /// Rename a saved path. The application binds no rename gesture yet; preference
    /// loading and the keyboard options tests exercise this presenter contract.
    pub fn rename_bookmark(
        &mut self,
        id: BookmarkId,
        name: String,
        send: &dyn Fn(Command) -> bool,
    ) -> bool {
        let mut preferences = self.preferences.values.clone();
        let Some(bookmark) = preferences
            .bookmarks
            .iter_mut()
            .find(|bookmark| bookmark.id == id)
        else {
            return false;
        };
        bookmark.name = name;
        if let Err(error) = bookmark.validate() {
            self.desktop.report("Cannot rename Hot Path", error.into());
            return false;
        }
        self.update_preferences(preferences, send);
        true
    }

    /// Change a saved path's slot without replacing either native location.
    /// Two occupied slots swap; an unnumbered path displaces only the slot.
    pub fn set_bookmark_slot(
        &mut self,
        id: BookmarkId,
        slot: Option<u8>,
        send: &dyn Fn(Command) -> bool,
    ) -> bool {
        if slot.is_some_and(|slot| !(1..=10).contains(&slot)) {
            return false;
        }
        let mut preferences = self.preferences.values.clone();
        // Active and inactive hot paths share the ten numbered slots.
        let mut entries: Vec<_> = preferences
            .bookmarks
            .iter_mut()
            .map(|bookmark| (bookmark.id, &mut bookmark.slot))
            .chain(
                preferences
                    .foreign_hot_paths
                    .iter_mut()
                    .map(|path| (path.id, &mut path.slot)),
            )
            .collect();
        let Some(index) = entries.iter().position(|(entry, _)| *entry == id) else {
            return false;
        };
        let previous_slot = *entries[index].1;
        if previous_slot == slot {
            return true;
        }
        if let Some(slot) = slot {
            for (_, taken) in &mut entries {
                if **taken == Some(slot) {
                    **taken = previous_slot;
                }
            }
        }
        *entries[index].1 = slot;
        self.update_preferences(preferences, send);
        true
    }

    /// Assign the current location, preserving every existing saved path.
    pub fn assign_bookmark_slot(
        &mut self,
        pane: PaneId,
        slot: u8,
        send: &dyn Fn(Command) -> bool,
    ) -> bool {
        if !(1..=10).contains(&slot) {
            return false;
        }
        // Named after the folder the panel shows: inside an archive that is the archive
        // folder, not the native folder the archive was opened from.
        let mut name = match self.panes[pane.index()].network.as_ref() {
            Some(network) => network.address.display.clone(),
            None => {
                let shown = self
                    .capture_bookmark_location(pane, String::new())
                    .map_or_else(
                        || self.panes[pane.index()].display_path().to_owned(),
                        |location| PathBuf::from(location.display_text()),
                    );
                shown
                    .file_name()
                    .unwrap_or(shown.as_os_str())
                    .to_string_lossy()
                    .into_owned()
            }
        };
        if name.len() > MAX_BOOKMARK_NAME_BYTES
            || name.trim().is_empty()
            || name.chars().any(char::is_control)
        {
            // A valid native basename can contain controls or expand beyond the
            // Unicode label bound when malformed bytes need replacement glyphs.
            name = format!("Hot Path {}", if slot == 10 { 0 } else { slot });
        }
        self.add_bookmark(pane, name, Some(slot), send)
    }

    pub fn jump_bookmark(
        &mut self,
        pane: PaneId,
        slot: u8,
        send: &dyn Fn(Command) -> bool,
    ) -> bool {
        let id = self
            .bookmarks()
            .iter()
            .find(|bookmark| bookmark.slot == Some(slot))
            .map(|bookmark| bookmark.id)
            .or_else(|| {
                self.foreign_hot_paths()
                    .iter()
                    .find(|path| path.slot == Some(slot))
                    .map(|path| path.id)
            });
        id.is_some_and(|id| self.open_bookmark(pane, id, send))
    }
}
#[cfg(test)]
#[path = "bookmark_capture_tests.rs"]
mod capture_tests;
