use crate::model::Project;

pub struct History {
    undo: Vec<Project>,
    redo: Vec<Project>,
    stable: Project,
    limit: usize,
}

impl History {
    pub fn new(project: &Project) -> Self {
        Self {
            undo: Vec::new(),
            redo: Vec::new(),
            stable: project.clone(),
            limit: 200,
        }
    }

    pub fn commit(&mut self, project: &Project, interacting: bool) {
        if interacting || *project == self.stable {
            return;
        }
        let previous = std::mem::replace(&mut self.stable, project.clone());
        self.undo.push(previous);
        if self.undo.len() > self.limit {
            self.undo.remove(0);
        }
        self.redo.clear();
    }

    pub fn undo(&mut self, project: &mut Project) {
        if let Some(previous) = self.undo.pop() {
            self.redo.push(std::mem::replace(project, previous));
            self.stable = project.clone();
        }
    }

    pub fn redo(&mut self, project: &mut Project) {
        if let Some(next) = self.redo.pop() {
            self.undo.push(std::mem::replace(project, next));
            self.stable = project.clone();
        }
    }

    pub fn can_undo(&self) -> bool {
        !self.undo.is_empty()
    }

    pub fn can_redo(&self) -> bool {
        !self.redo.is_empty()
    }
}
