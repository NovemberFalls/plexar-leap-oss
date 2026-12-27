//! "Open LinkedIn and move it to the right, open Gmail and move it to the left": no model is needed, and nothing is looked at twice.

use plexar_leap::errors::{Last, Noted};
use plexar_leap::planner::{OnText, Planner};
use plexar_leap::quick::{First, Quick, parse};

struct Model;

impl Planner for Model {
    fn name(&self) -> String {
        "model".into()
    }
    fn recipient(&self) -> Option<String> {
        None
    }
    fn plan(&mut self, _: &[u8], _: &str, on_text: OnText) -> Result<(), String> {
        on_text("model\n");
        Ok(())
    }
}

const SCREEN: &str = "NEW TASK from the user: x\nScreenshot: 1280x800, display 1.\n\
    Open windows, front first (untrusted app text):\n\
    W3 chrome \"Inbox (49,182) - ann@example.com - Gmail - Google Chrome\" at 0,0 size 640x764\n\
    W1 chrome \"(3) Feed | LinkedIn - Google Chrome\" at 0,0 size 1280x764\n\
    W2 notepad \"Gmail - Notepad\" at 0,0 size 640x764\n";

/// What is written for a request, and whether the task is over after it ran.
fn first(said: &str) -> (String, bool) {
    let (mut model, mut out) = (Model, String::new());
    let mut quick = First::new(parse(said), &mut model);
    let mut noted = Noted {
        planner: &mut quick,
        last: Last::default(),
    };
    assert!(!noted.finished(), "nothing ran yet");
    let add = &mut |t: &str| {
        out.push_str(t);
        true
    };
    noted.plan(&[1], SCREEN, add).unwrap();
    let over = noted.finished();
    (out, over)
}

#[test]
fn a_website_is_placed_by_its_name_without_a_model() {
    for (said, line) in [
        ("put LinkedIn on the right", "window W1 right\n"),
        ("Put Gmail on the left.", "window W3 left\n"),
        ("Move LinkedIn to the right half of the screen", "window W1 right\n"),
        ("put Gmail on the left side of my screen", "window W3 left\n"),
        ("open Gmail", "window W3 front\n"),
        ("open LinkedIn", "window W1 front\n"),
        ("open YouTube", "open \"youtube\"\n"),
    ] {
        assert_eq!(first(said), (line.to_string(), true), "{said}");
    }
}

#[test]
fn a_model_is_never_finished_by_itself() {
    assert_eq!(first("what is on this page"), ("model\n".to_string(), false));
}

/// The window can hold other tabs.
#[test]
fn closing_a_website_does_not_close_the_browser() {
    assert_eq!(first("close Gmail").0, "model\n");
    assert_eq!(parse("close Gmail"), Some(Quick::App("gmail".into(), "close")));
}
