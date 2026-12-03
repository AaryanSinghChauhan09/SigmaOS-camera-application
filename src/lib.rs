// SPDX-License-Identifier: GPL-3.0-or-later
//! SigmaOS-camera-application: camera application component model.
//!
//! Real implementation: cameras, events, validation, deterministic storage.
//! Replaces the placeholder stub.

use std::collections::BTreeMap;
use std::fmt;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Camera {
    pub id: String,
    pub name: String,
    pub kind: String,
    pub detail: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Event {
    pub id: String,
    pub subject: String,
    pub detail: String,
    pub timestamp: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CameraApplicationError {
    EmptyCameraName,
    DuplicateCamera(String),
    EmptyEventSubject,
}

impl fmt::Display for CameraApplicationError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::EmptyCameraName => write!(f, "camera name must not be empty"),
            Self::DuplicateCamera(id) => write!(f, "duplicate camera {:?}", id),
            Self::EmptyEventSubject => write!(f, "event subject must not be empty"),
        }
    }
}

impl std::error::Error for CameraApplicationError {}

pub struct CameraApplication {
    pub name: String,
    cameras: BTreeMap<String, Camera>,
    events: BTreeMap<String, Event>,
}

impl CameraApplication {
    pub fn new(name: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            cameras: BTreeMap::new(),
            events: BTreeMap::new(),
        }
    }

    pub fn add_camera(&mut self, item: Camera) -> Result<(), CameraApplicationError> {
        if item.name.trim().is_empty() {
            return Err(CameraApplicationError::EmptyCameraName);
        }
        let id = item.id.clone();
        if self.cameras.contains_key(&id) {
            return Err(CameraApplicationError::DuplicateCamera(id.clone()));
        }
        self.cameras.insert(id, item);
        Ok(())
    }

    pub fn camera_count(&self) -> usize {
        self.cameras.len()
    }

    pub fn get_camera(&self, id: &str) -> Option<&Camera> {
        self.cameras.get(id)
    }

    pub fn add_event(&mut self, event: Event) -> Result<(), CameraApplicationError> {
        if event.subject.trim().is_empty() {
            return Err(CameraApplicationError::EmptyEventSubject);
        }
        self.events.insert(event.id.clone(), event);
        Ok(())
    }

    pub fn event_count(&self) -> usize {
        self.events.len()
    }

    pub fn get_event(&self, id: &str) -> Option<&Event> {
        self.events.get(id)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_camera(id: &str, name: &str) -> Camera {
        Camera {
            id: id.into(),
            name: name.into(),
            kind: "default".into(),
            detail: String::new(),
        }
    }

    #[test]
    fn test_create() {
        let m = CameraApplication::new("CameraApplication");
        assert_eq!(m.name, "CameraApplication");
        assert_eq!(m.camera_count(), 0);
        assert_eq!(m.event_count(), 0);
    }

    #[test]
    fn test_add_camera() {
        let mut m = CameraApplication::new("CameraApplication");
        m.add_camera(sample_camera("a1", "Alpha")).unwrap();
        assert_eq!(m.camera_count(), 1);
        assert!(m.get_camera("a1").is_some());
    }

    #[test]
    fn test_empty_name_rejected() {
        let mut m = CameraApplication::new("CameraApplication");
        assert!(m.add_camera(sample_camera("x", "   ")).is_err());
    }

    #[test]
    fn test_duplicate_rejected() {
        let mut m = CameraApplication::new("CameraApplication");
        m.add_camera(sample_camera("x", "One")).unwrap();
        assert!(m.add_camera(sample_camera("x", "Two")).is_err());
    }

    #[test]
    fn test_event_validation() {
        let mut m = CameraApplication::new("CameraApplication");
        let bad = Event { id: "e1".into(), subject: "".into(), detail: String::new(), timestamp: 0 };
        assert!(m.add_event(bad).is_err());
        let good = Event { id: "e1".into(), subject: "boot".into(), detail: String::new(), timestamp: 1 };
        m.add_event(good).unwrap();
        assert_eq!(m.event_count(), 1);
    }
}
