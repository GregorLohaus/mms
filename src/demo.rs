//! The song mms opens with where it is given no other: a project file like any other, made with mms's own
//! tools and brought along with its media.

use crate::file;
use crate::model::Project;
use crate::session::Selection;

pub const NAME: &str = "First Light";
const FILE: &[u8] = include_bytes!("../assets/demo.mmsp");

/// The song and what is selected in it; an empty project where its media can't be written to disk.
pub fn open() -> (Project, Selection) {
    match file::from_bytes(FILE) {
        Ok(loaded) => (loaded.project, loaded.selection),
        Err(e) => {
            eprintln!("The demo project: {e}");
            crate::app::new_project()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::ClipKind;

    #[test]
    fn the_demo_opens_whole_and_stands_on_its_own() {
        let loaded = file::from_bytes(FILE).unwrap();
        assert!(loaded.history.is_none(), "how it was made is not brought along");
        let document = file::document(&loaded.project, &loaded.selection, false);
        let media = file::media_in(&document);
        assert!(!media.is_empty() && media.iter().all(|id| crate::media_store::resolve(id).is_some()), "all its media are in it");
        let tracks = &loaded.project.tracks;
        assert!(tracks.iter().flat_map(|t| &t.devices).all(|d| d.plugin.is_none()), "it needs no plugin");
        for kind in [ClipKind::Midi, ClipKind::Audio, ClipKind::Animation] {
            assert!(tracks.iter().flat_map(|t| &t.clips).any(|c| c.kind() == kind), "it shows {kind:?} clips");
        }
        assert!(tracks.iter().any(|t| t.is_return) && tracks.iter().any(|t| t.group) && tracks.iter().any(|t| !t.automation.is_empty()));
        let mut again = loaded.project.clone();
        again.update_bank(&loaded.project);
        assert_eq!(again, loaded.project, "opening it changes nothing");
    }
}
