//! The processes there are on Windows, by the name of their program: what whose window it is and who plays
//! what is told by.

use std::collections::{HashMap, HashSet};

use windows::Win32::Foundation::CloseHandle;
use windows::Win32::System::Diagnostics::ToolHelp::{CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW, TH32CS_SNAPPROCESS};
use windows::Win32::System::Threading::{OpenProcess, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION, QueryFullProcessImageNameW};
use windows::core::PWSTR;

/// A program's name: its file's, without the folder and the `.exe`.
fn stem(file: &str) -> String {
    let name = file.rsplit(['\\', '/']).next().unwrap_or(file);
    let cut = name.len().saturating_sub(4);
    match name.get(cut..) {
        Some(end) if cut > 0 && end.eq_ignore_ascii_case(".exe") => name[..cut].to_owned(),
        _ => name.to_owned(),
    }
}

pub fn name(pid: u32) -> Option<String> {
    let mut path = [0u16; 1024];
    let mut len = path.len() as u32;
    unsafe {
        let process = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid).ok()?;
        let asked = QueryFullProcessImageNameW(process, PROCESS_NAME_WIN32, PWSTR(path.as_mut_ptr()), &mut len);
        let _ = CloseHandle(process);
        asked.ok()?;
    }
    Some(stem(&String::from_utf16_lossy(&path[..len as usize]))).filter(|n| !n.is_empty())
}

/// Every process: its program's name and which process started it.
#[derive(Default)]
pub struct Processes(HashMap<u32, (u32, String)>);

impl Processes {
    pub fn now() -> Self {
        let mut found = HashMap::new();
        unsafe {
            let Ok(all) = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) else { return Self::default() };
            let mut entry = PROCESSENTRY32W { dwSize: size_of::<PROCESSENTRY32W>() as u32, ..Default::default() };
            let mut more = Process32FirstW(all, &mut entry);
            while more.is_ok() {
                let len = entry.szExeFile.iter().position(|c| *c == 0).unwrap_or(entry.szExeFile.len());
                found.insert(entry.th32ProcessID, (entry.th32ParentProcessID, stem(&String::from_utf16_lossy(&entry.szExeFile[..len]))));
                more = Process32NextW(all, &mut entry);
            }
            let _ = CloseHandle(all);
        }
        Self(found)
    }

    pub fn named(&self, name: &str) -> Vec<u32> {
        self.0.iter().filter(|(_, (_, n))| n.eq_ignore_ascii_case(name)).map(|(pid, _)| *pid).collect()
    }

    /// Those that started `pid`, the nearest first.
    fn above(&self, pid: u32) -> Vec<u32> {
        let mut out = Vec::new();
        let mut at = pid;
        while let Some((parent, _)) = self.0.get(&at) {
            if *parent == 0 || *parent == pid || out.contains(parent) || !self.0.contains_key(parent) {
                break;
            }
            out.push(*parent);
            at = *parent;
        }
        out
    }

    /// The processes that have, with what each started, all of `pids` and what they started, but nothing of
    /// `own`: one that started `own` gives way to the others it started. The desktop, which starts nearly
    /// everything, doesn't: it has nothing then.
    pub fn roots(&self, pids: &[u32], own: u32) -> Vec<u32> {
        let mut wanted: HashSet<u32> = pids.iter().copied().filter(|p| self.0.contains_key(p)).collect();
        let over_own: HashSet<u32> = self.above(own).into_iter().chain([own]).collect();
        while let Some(&pid) = wanted.iter().find(|p| over_own.contains(p)) {
            wanted.remove(&pid);
            if pid != own && !self.0[&pid].1.eq_ignore_ascii_case("explorer") {
                wanted.extend(self.0.iter().filter(|(child, (parent, _))| *parent == pid && **child != pid).map(|(child, _)| *child));
            }
        }
        let mut out: Vec<u32> = wanted.iter().copied().filter(|p| !self.above(*p).iter().any(|a| wanted.contains(a))).collect();
        out.sort_unstable();
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_program_is_called_as_its_file_is() {
        assert_eq!(stem(r"C:\Program Files\Mozilla Firefox\firefox.exe"), "firefox");
        assert_eq!((stem("Discord.EXE"), stem("System"), stem(".exe"), stem("ö.exe")), ("Discord".into(), "System".into(), ".exe".into(), "ö".into()));
        let own = std::process::id();
        let name = name(own).unwrap();
        assert!(Processes::now().named(&name).contains(&own), "{name}");
    }

    #[test]
    fn a_programs_processes_are_taken_by_the_first_of_them_and_never_mms() {
        let all = [(1, 0, "explorer"), (2, 1, "firefox"), (3, 2, "firefox"), (4, 1, "terminal"), (5, 4, "shell"), (6, 5, "mms"), (7, 5, "player"), (8, 6, "ffmpeg"), (9, 1, "firefox")];
        let all = Processes(all.into_iter().map(|(pid, parent, name)| (pid, (parent, name.to_owned()))).collect());
        assert_eq!(all.roots(&all.named("Firefox"), 6), [2, 9], "each that was started by itself");
        assert_eq!(all.roots(&[4], 6), [7], "what else was started where mms was");
        assert_eq!(all.roots(&[1], 6), [0u32; 0]);
        assert_eq!(all.roots(&[6, 100], 6), [0u32; 0]);
    }
}
