use super::place::{Place, PlaceKey};
use std::collections::{BTreeMap, BTreeSet};
use syl_hir::LocalId;

#[derive(Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub(super) enum EndpointSide {
    Local,
    LocalSignal,
    Returned,
}

#[derive(Clone)]
#[non_exhaustive]
pub(super) struct CapabilityScope {
    bindings: BTreeMap<LocalId, FieldCaps>,
    pub(super) drives: DriveFacts,
}

#[derive(Clone, Default)]
pub(super) struct DriveFacts {
    local: BTreeSet<PlaceKey>,
    connected: BTreeSet<PlaceKey>,
}

impl DriveFacts {
    pub(super) fn mark_local(&mut self, place: &Place) {
        self.local.insert(place.key());
        self.mark_connected(place);
    }

    pub(super) fn mark_connected(&mut self, place: &Place) {
        self.connected.insert(place.key());
    }

    pub(super) fn extend(&mut self, more: Self) {
        self.local.extend(more.local);
        self.connected.extend(more.connected);
    }

    pub(super) fn common(mut self, other: Self) -> Self {
        self.local.retain(|key| other.local.contains(key));
        self.connected.retain(|key| other.connected.contains(key));
        self
    }
}

impl CapabilityScope {
    pub(super) fn new() -> Self {
        Self {
            bindings: BTreeMap::new(),
            drives: DriveFacts::default(),
        }
    }

    pub(super) fn insert(&mut self, id: LocalId, caps: FieldCaps) {
        self.bindings.insert(id, caps);
    }

    pub(super) fn can_read(&self, place: &Place) -> bool {
        if self.drives.local.contains(&place.key())
            && self
                .bindings
                .get(&place.root_id())
                .is_some_and(FieldCaps::can_read_local_drive)
        {
            return true;
        }
        self.bindings
            .get(&place.root_id())
            .map(|caps| caps.can_read(place.field()))
            .unwrap_or(false)
    }

    pub(super) fn contains(&self, place: &Place) -> bool {
        self.bindings.contains_key(&place.root_id())
    }

    pub(super) fn can_write(&self, place: &Place) -> bool {
        self.bindings
            .get(&place.root_id())
            .map(|caps| caps.can_write(place.field()))
            .unwrap_or(false)
    }

    pub(super) fn can_observe_driven_field(&self, place: &Place) -> bool {
        // Only a declared view field can receive the additional permission.
        // An output scalar or an untyped local is never an endpoint.
        self.bindings.get(&place.root_id()).is_some_and(|caps| {
            place
                .field()
                .is_some_and(|field| caps.drivable.contains(field))
        }) && (self.drives.connected.contains(&place.key())
            || place
                .array_field_key()
                .is_some_and(|key| self.drives.connected.contains(&key)))
    }
}

#[derive(Clone)]
#[non_exhaustive]
pub(super) struct FieldCaps {
    whole_read: bool,
    whole_write: bool,
    read_local_drives: bool,
    pub(super) readable: BTreeSet<String>,
    pub(super) drivable: BTreeSet<String>,
}

impl FieldCaps {
    pub(super) fn empty() -> Self {
        Self {
            whole_read: false,
            whole_write: false,
            read_local_drives: false,
            readable: BTreeSet::new(),
            drivable: BTreeSet::new(),
        }
    }

    pub(super) fn whole() -> Self {
        Self {
            whole_read: true,
            whole_write: true,
            read_local_drives: false,
            readable: BTreeSet::new(),
            drivable: BTreeSet::new(),
        }
    }

    pub(super) fn read_only() -> Self {
        Self {
            whole_read: true,
            whole_write: false,
            read_local_drives: false,
            readable: BTreeSet::new(),
            drivable: BTreeSet::new(),
        }
    }

    pub(super) fn write_only() -> Self {
        Self {
            whole_read: false,
            whole_write: true,
            read_local_drives: false,
            readable: BTreeSet::new(),
            drivable: BTreeSet::new(),
        }
    }

    pub(super) fn read_write() -> Self {
        Self {
            whole_read: true,
            whole_write: true,
            read_local_drives: false,
            readable: BTreeSet::new(),
            drivable: BTreeSet::new(),
        }
    }

    pub(super) fn with_local_drive_readback(mut self) -> Self {
        self.read_local_drives = true;
        self
    }

    fn can_read(&self, field: Option<&str>) -> bool {
        self.whole_read || field.is_some_and(|field| self.readable.contains(field))
    }

    fn can_write(&self, field: Option<&str>) -> bool {
        self.whole_write || field.is_some_and(|field| self.drivable.contains(field))
    }

    /// An open inout is legal. A view needs a connection if any field is input-only.
    pub(super) fn requires_input(&self) -> bool {
        (self.whole_read && !self.whole_write) || !self.readable.is_subset(&self.drivable)
    }

    /// Explicitly discarding a port is stricter than omitting it. Every
    /// physical leaf must exist and be output-only, including view fields.
    pub(super) fn disconnect_error(&self) -> Option<String> {
        if self.whole_read {
            let direction = if self.whole_write {
                "an inout"
            } else {
                "an input"
            };
            return Some(format!(
                "_ requires a pure output, but this port is {direction}"
            ));
        }
        if let Some(field) = self.readable.difference(&self.drivable).next() {
            return Some(format!("the view requires an input for {field}"));
        }
        if let Some(field) = self.readable.first() {
            return Some(format!("the view contains the inout field {field}"));
        }
        if !self.whole_write && self.drivable.is_empty() {
            return Some("the view has no outputs".into());
        }
        None
    }

    fn can_read_local_drive(&self) -> bool {
        self.read_local_drives
    }

    pub(super) fn readable_fields(&self) -> impl Iterator<Item = &str> {
        self.readable.iter().map(String::as_str)
    }

    pub(super) fn drivable_fields(&self) -> impl Iterator<Item = &str> {
        self.drivable.iter().map(String::as_str)
    }
}
