//! "Log error: it typed in the wrong box". The last request is kept in memory;
//! only when the user says so is it written, on this computer, to learn from.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Instant, SystemTime, UNIX_EPOCH};

use serde::Serialize;

use crate::planner::{OnText, Planner};

/// Everything about one request.
#[derive(Default, Serialize)]
pub struct Record {
    pub said: String,
    /// The requests before it and how they ended.
    pub before: Vec<(String, String)>,
    pub planner: String,
    pub turns: Vec<Turn>,
    /// What the user saw in the bar.
    pub shown: Vec<String>,
    pub end: String,
    /// The last screenshot the planner got.
    #[serde(skip)]
    pub picture: Vec<u8>,
    /// When its last turn ended.
    #[serde(skip)]
    pub at: Option<Instant>,
}

#[derive(Serialize)]
pub struct Turn {
    pub asked: String,
    pub reply: String,
    pub ms: u128,
    /// From the end of the turn before: carrying it out, and looking at the screen.
    pub before_ms: Option<u128>,
}

pub type Last = Arc<Mutex<Record>>;

pub fn folder() -> Option<PathBuf> {
    Some(leap_core::consent::default_path()?.with_file_name("errors"))
}

/// A new name for an error, from the time.
pub fn id() -> String {
    let now = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default();
    format!("error-{}", now.as_millis())
}

/// Write it, again under the same `id` when there is more to say.
pub fn save(dir: &Path, id: &str, remark: &str, last: &Record) -> Result<(), String> {
    let err = |e: std::io::Error| format!("could not save the error: {e}");
    let v = serde_json::json!({ "remark": remark, "version": env!("CARGO_PKG_VERSION"), "request": last });
    std::fs::create_dir_all(dir).map_err(err)?;
    // It holds pictures of the screen: for this user only. On Windows the profile folder is that already.
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700)).map_err(err)?;
    }
    let text = serde_json::to_string_pretty(&v).map_err(|e| e.to_string())?;
    std::fs::write(dir.join(format!("{id}.json")), text).map_err(err)?;
    if !last.picture.is_empty() {
        std::fs::write(dir.join(format!("{id}.jpg")), &last.picture).map_err(err)?;
    }
    Ok(())
}

/// Notes what goes to the planner and what it answers.
pub struct Noted<'a> {
    pub planner: &'a mut dyn Planner,
    pub last: Last,
}

impl Planner for Noted<'_> {
    fn name(&self) -> String {
        self.planner.name()
    }
    fn recipient(&self) -> Option<String> {
        self.planner.recipient()
    }
    fn limited(&self) -> bool {
        self.planner.limited()
    }
    fn grid(&self) -> bool {
        self.planner.grid()
    }
    fn finished(&self) -> bool {
        self.planner.finished()
    }
    fn blind(&self, windows: Option<&str>) -> bool {
        self.planner.blind(windows)
    }
    fn warm(&mut self) -> Result<(), String> {
        self.planner.warm()
    }
    fn new_task(&mut self) {
        self.planner.new_task();
    }
    fn plan(&mut self, jpeg: &[u8], text: &str, on_text: OnText) -> Result<(), String> {
        let begun = Instant::now();
        let mut reply = String::new();
        let done = self.planner.plan(jpeg, text, &mut |t| {
            reply.push_str(t);
            on_text(t)
        });
        let mut last = self.last.lock().unwrap_or_else(PoisonError::into_inner);
        last.picture = jpeg.to_vec();
        let before_ms = last.at.map(|at| begun.duration_since(at).as_millis());
        last.at = Some(Instant::now());
        last.turns.push(Turn {
            asked: text.into(),
            reply,
            ms: begun.elapsed().as_millis(),
            before_ms,
        });
        done
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_error_is_kept_with_its_picture_and_a_later_remark() {
        let dir = std::env::temp_dir().join(id());
        let last = Last::default();
        let mut demo = crate::planner::make("demo").unwrap();
        let mut noted = Noted {
            planner: demo.as_mut(),
            last: last.clone(),
        };
        noted.plan(b"picture", "the task", &mut |_| true).unwrap();
        let last = last.lock().unwrap();
        save(&dir, "e", "", &last).unwrap();
        save(&dir, "e", "wrong box", &last).unwrap();
        let v: serde_json::Value = serde_json::from_slice(&std::fs::read(dir.join("e.json")).unwrap()).unwrap();
        assert_eq!(v["remark"], "wrong box");
        assert_eq!(v["request"]["turns"][0]["asked"], "the task");
        assert!(
            v["request"]["turns"][0]["reply"]
                .as_str()
                .unwrap()
                .starts_with("scroll")
        );
        assert_eq!(std::fs::read(dir.join("e.jpg")).unwrap(), b"picture");
        assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 2);
        std::fs::remove_dir_all(dir).unwrap();
    }
}
