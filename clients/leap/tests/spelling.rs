//! Logged: "To Lee at ford-it.com. His last name is Ford, which is F-O-O-R-D" went to a made-up address.
use plexar_leap::spelling::correct;

#[test]
fn a_spelled_name_corrects_the_misheard_one_everywhere() {
    for (heard, meant) in [
        (
            "Send an email. To Lee at ford-it.com. His last name is Ford, which is F-O-O-R-D as in David.",
            "Send an email. To lee@foord-it.com. His last name is Foord, which is F-O-O-R-D as in David.",
        ),
        (
            "Write to Jon Smith, S M Y T H, that I am late.",
            "Write to Jon Smyth, S M Y T H, that I am late.",
        ),
        (
            "Open the page of Kathrin. That is C-A-T-H-R-I-N.",
            "Open the page of Kathrin. That is C-A-T-H-R-I-N.",
        ),
        ("Search for meier, M.A.I.E.R.", "Search for maier, M.A.I.E.R."),
        // The one that is spelled right is there, so the other is somebody else.
        ("Email John and Jon, J-O-N.", "Email John and Jon, J-O-N."),
        // Nothing that sounds alike: leave it.
        ("Open Chrome. Press A B C.", "Open Chrome. Press A B C."),
        ("Press A B C and wait.", "Press A B C and wait."),
        (
            "Look up U.S.A. rules and use Chrome.",
            "Look up U.S.A. rules and use Chrome.",
        ),
        ("Help with the H.T.T.P. error.", "Help with the H.T.T.P. error."),
        ("Stop the S.M.T.P. service.", "Stop the S.M.T.P. service."),
        ("Use U.S.A. settings.", "Use U.S.A. settings."),
        ("Email Jan, J-O-N.", "Email Jon, J-O-N."),
        ("Go back to work. Open W-O-R-D.", "Go back to work. Open W-O-R-D."),
        (
            "Mail Lee at ford-it.com, last name F-O-O-R-D.",
            "Mail lee@foord-it.com, last name F-O-O-R-D.",
        ),
        ("Turn on the TV. I said T-V.", "Turn on the TV. I said T-V."),
        ("Open Word, plan A or B.", "Open Word, plan A or B."),
    ] {
        assert_eq!(correct(heard), meant);
        assert_eq!(correct(meant), meant, "twice is the same as once");
    }
}

#[test]
fn a_spoken_mail_address_is_written_as_one() {
    for (heard, meant) in [
        (
            "Send an email to Ann at example.com.",
            "Send an email to ann@example.com.",
        ),
        (
            "Send a mail to Ann at shop.example.co.uk that I am late",
            "Send a mail to ann@shop.example.co.uk that I am late",
        ),
        ("Email Bob at my-shop.de, please.", "Email bob@my-shop.de, please."),
        // Two names: nobody knows how that address is written.
        (
            "Send an email to Ann Lee at example.com.",
            "Send an email to Ann Lee at example.com.",
        ),
        ("Send an email to ann@example.com.", "Send an email to ann@example.com."),
        // No mail, or no address.
        ("I want to look at example.com.", "I want to look at example.com."),
        ("Say hello to Ann at example.com.", "Say hello to Ann at example.com."),
        ("Send an email to Ann at noon.", "Send an email to Ann at noon."),
        (
            "Read my email and go to look at example.com.",
            "Read my email and go to look at example.com.",
        ),
        ("", ""),
    ] {
        assert_eq!(correct(heard), meant);
    }
}

#[test]
fn other_words_stay_as_they_are() {
    for said in [
        "Öffne  Chrome – bitte!",
        "日本語を開いて",
        "É-T-É, l'été at www.exämple.com",
        "a",
        "A-B-C",
    ] {
        assert_eq!(correct(said), said);
    }
}

#[test]
fn compound_mail_address_takes_spelled_part() {
    for (heard, meant) in [
        (
            "Email annaford@example.com. Ford is spelled F O O R D.",
            "Email annafoord@example.com. Foord is spelled F O O R D.",
        ),
        (
            "Email annaford@example.com. Foord is spelled F O O R D.",
            "Email annafoord@example.com. Foord is spelled F O O R D.",
        ),
        // Short 3-letter spellings must not rewrite unrelated local-parts.
        (
            "Email jason@example.com. Jon is spelled J-O-N.",
            "Email jason@example.com. Jon is spelled J-O-N.",
        ),
        // Unrelated suffix length mismatch must stay untouched.
        (
            "Email annafor@example.com. Foord is spelled F O O R D.",
            "Email annafor@example.com. Foord is spelled F O O R D.",
        ),
    ] {
        assert_eq!(correct(heard), meant);
        assert_eq!(correct(meant), meant, "idempotent");
    }
}
