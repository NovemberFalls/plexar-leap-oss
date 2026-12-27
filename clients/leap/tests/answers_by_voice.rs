//! What people say to an answer that Leap shows, and what is for the computer instead.
use plexar_leap::voice::{is_update, to_answer, to_yes_no};

#[test]
fn what_is_said_to_a_shown_answer_is_for_the_answer() {
    for (said, want) in [
        ("Close.", "close"),
        ("Leap, close it, please.", "close"),
        ("Close that", "close"),
        ("Close this.", "close"),
        ("Close the answer", "close"),
        ("Close the message.", "close"),
        ("Close the text", "close"),
        ("Dismiss", "close"),
        ("Hide it.", "close"),
        ("Never mind.", "close"),
        ("Be quiet.", "quiet"),
        ("Quiet, please", "quiet"),
        ("Stop talking.", "quiet"),
        ("Stop reading", "quiet"),
        ("Silence", "quiet"),
        ("Read it aloud.", "read"),
        ("Read it to me", "read"),
        ("Leap, read the answer.", "read"),
        ("Show it.", "show"),
        ("Show me", "show"),
        ("Show the answer, please.", "show"),
    ] {
        assert_eq!(to_answer(said, true, false), Some(want), "{said}");
        assert_eq!(to_answer(said, false, false), None, "nothing is shown: {said}");
    }
}

#[test]
fn a_request_stays_a_request() {
    for said in [
        "Close Chrome.",
        "Close the window",
        "Close this tab",
        "Close it and open Spotify",
        "Read this page to me",
        "Show me my mail",
        "Stop",
        "Hide the taskbar",
        "Quiet the music",
        "",
    ] {
        assert_eq!(to_answer(said, true, false), None, "{said}");
    }
}

#[test]
fn yes_and_no_are_answers() {
    for said in [
        "Yes.",
        "Leap, yes please",
        "Yeah, go ahead",
        "Okay",
        "Do it.",
        "Yes, send it",
    ] {
        assert_eq!(to_yes_no(said), Some(true), "{said}");
    }
    for said in [
        "No.",
        "Leap, no",
        "Don\u{2019}t",
        "No, wait for Bob",
        "Do not send it",
        "cancel that",
    ] {
        assert_eq!(to_yes_no(said), Some(false), "{said}");
    }
    for said in [
        "",
        "Open Chrome",
        "Yes, but change the date first",
        "Send it to Bob",
        "yesterday",
        "you can go",
    ] {
        assert_eq!(to_yes_no(said), None, "{said}");
    }
}

/// Logged: "close messages" after Leap had asked something was taken for an app.
#[test]
fn a_question_of_leap_is_closed_as_a_message() {
    for said in [
        "close Messages",
        "Close message.",
        "Dismiss the message, please",
        "close your question",
    ] {
        assert_eq!(to_answer(said, false, true), Some("close"), "{said}");
        assert_eq!(to_answer(said, false, false), None, "nothing was asked: {said}");
    }
    for said in [
        "close it",
        "close Chrome",
        "close the message from Ann",
        "open the message",
    ] {
        assert_eq!(to_answer(said, false, true), None, "{said}");
    }
}

#[test]
fn updates_of_leap_are_asked_for_by_voice() {
    for said in [
        "Check for updates.",
        "Can you check for updates, please?",
        "Leap, update yourself",
        "Update Plexar Leap",
    ] {
        assert!(is_update(said), "{said}");
    }
    for said in [
        "Check for Windows updates",
        "Update Chrome",
        "Check for updates in Steam",
        "update the table",
    ] {
        assert!(!is_update(said), "{said}");
    }
}
