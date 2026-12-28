//! Pins the kitty control-section parser and reply format: accepted keys and defaults, the
//! medium and image-number rules, continuation detection, and quiet modes.

use super::*;

#[test]
fn claude_codes_first_chunk_parses_to_a_virtual_png_transmit() {
    // The header Claude Code sends: PNG, transmit and display, quiet, virtual placement, more to come.
    let command = KittyCommand::parse(b"a=T,t=d,f=100,q=2,U=1,i=7,c=16,r=6,m=1").expect("valid");
    assert_eq!(command.action, KittyAction::TransmitAndDisplay);
    assert_eq!(command.medium, KittyMedium::Direct);
    assert_eq!((command.format, command.quiet, command.image_id), (100, 2, 7));
    assert_eq!((command.cols, command.rows), (16, 6));
    assert!(command.virtual_placement && command.more && !command.continuation_only);
}

#[test]
fn defaults_follow_the_protocol() {
    // An empty control section is a direct RGBA transmit with every reply enabled.
    let command = KittyCommand::parse(b"").expect("valid");
    assert_eq!(command.action, KittyAction::Transmit);
    assert_eq!((command.format, command.quiet, command.more), (32, 0, false));
    assert!(!command.continuation_only, "no keys is not a continuation");
}

#[test]
fn only_m_and_q_keys_make_a_continuation() {
    // A later chunk carries m (and possibly q); any other key starts a new command.
    assert!(KittyCommand::parse(b"m=1").expect("valid").continuation_only);
    assert!(KittyCommand::parse(b"m=0,q=2").expect("valid").continuation_only);
    assert!(!KittyCommand::parse(b"m=1,i=3").expect("valid").continuation_only);
}

/// Files and temporary files have distinct semantics; shared memory stays refused.
#[test]
fn kitty_file_media_round_trip_without_aliasing_shared_memory() {
    let file = KittyCommand::parse(b"t=f,S=3,O=7").unwrap();
    let temp = KittyCommand::parse(b"t=t,S=3,O=7").unwrap();
    assert_eq!(KittyCommand::parse(b"t=s").unwrap().medium, KittyMedium::Refused);
    assert_eq!(KittyCommand::parse(b"t=x"), Err(KittyCommandError::Invalid));
    assert_ne!(file.medium, temp.medium);
    for (command, medium) in [(file, "t=f"), (temp, "t=t")] {
        assert_ne!(command.medium, KittyMedium::Direct);
        assert_ne!(command.medium, KittyMedium::Refused);
        assert_control_keys(command, &[medium, "S=3", "O=7"]);
    }
}

/// The host receives canonical text, not the wire header. Check keys independently of order.
fn assert_control_keys(command: KittyCommand, keys: &[&str]) {
    let text = command.control_text();
    for key in keys {
        assert!(text.split(',').any(|pair| pair == *key), "missing {key} in {text}");
    }
    assert_eq!(KittyCommand::parse(text.as_bytes()).unwrap().control_text(), text);
}

/// A number addresses an image independently of its id, including both number-delete selectors.
#[test]
fn kitty_number_controls_and_delete_selectors_round_trip() {
    for control in ["i=3,I=13", "I=13,i=3", "I=4294967296", "I=-1"] {
        assert_eq!(KittyCommand::parse(control.as_bytes()), Err(KittyCommandError::Invalid));
    }
    let command = KittyCommand::parse(b"a=T,I=13").unwrap();
    assert_eq!(command.image_id, 0);
    assert_control_keys(command, &["a=T", "I=13"]);
    for selector in ["d=n", "d=N"] {
        let command = KittyCommand::parse(format!("a=d,{selector},I=13,p=7").as_bytes()).unwrap();
        assert_ne!(command.delete, Some(KittyDelete::Unsupported));
        assert_control_keys(command, &[selector, "I=13", "p=7"]);
    }
}

/// Both valid commands and malformed headers retain the number for error replies and honor quiet.
#[test]
fn kitty_number_replies_target_the_number_without_a_synthetic_id() {
    let target = KittyCommand::reply_target(b"I=13,bad,q=1");
    assert_eq!(target.reply("EINVAL:x").unwrap(), b"\x1b_GI=13;EINVAL:x\x1b\\");
    assert!(target.reply("OK").is_none());
    assert!(KittyCommand::reply_target(b"I=13,bad,q=2").reply("EINVAL:x").is_none());
    let command = KittyCommand::parse(b"I=13").unwrap();
    assert_eq!(command.reply("OK").unwrap(), b"\x1b_GI=13;OK\x1b\\");
}

/// Crop coordinates are unsigned source pixels, not the placement's cell dimensions.
#[test]
fn kitty_crop_controls_survive_canonicalization() {
    let command = KittyCommand::parse(b"a=p,i=9,x=2,y=3,w=4,h=5,c=6,r=7").unwrap();
    assert_control_keys(command, &["x=2", "y=3", "w=4", "h=5", "c=6", "r=7"]);
    for key in ["x", "y", "w", "h"] {
        assert_eq!(
            KittyCommand::parse(format!("{key}=-1").as_bytes()),
            Err(KittyCommandError::Invalid)
        );
    }
}

/// Compression metadata survives staging; unknown compression and actions stay unsupported.
#[test]
fn kitty_direct_zlib_controls_round_trip() {
    assert_eq!(KittyCommand::parse(b"a=f"), Err(KittyCommandError::Unsupported));
    assert_eq!(KittyCommand::parse(b"f=8"), Err(KittyCommandError::Invalid));
    assert_eq!(KittyCommand::parse(b"o=x"), Err(KittyCommandError::Unsupported));
    assert_control_keys(KittyCommand::parse(b"f=100,o=z,S=108").unwrap(), &["o=z", "S=108"]);
    assert_control_keys(KittyCommand::parse(b"o=z,f=24,s=1,v=1").unwrap(), &["o=z", "f=24"]);
}

/// Validate the whole header, regardless of key order, before staging a file or compressed PNG.
#[test]
fn kitty_invalid_compression_and_size_combinations_are_einval() {
    for control in ["t=f,o=z", "o=z,t=t", "o=z,f=100", "f=100,o=z,S=0", "S=-1", "O=bad"] {
        assert_eq!(
            KittyCommand::parse(control.as_bytes()),
            Err(KittyCommandError::Invalid),
            "{control}"
        );
    }
}

#[test]
fn malformed_values_are_invalid_and_unknown_keys_are_ignored() {
    // Numbers must be decimal; a key without a value is malformed; unknown keys are skipped.
    assert_eq!(KittyCommand::parse(b"i=abc"), Err(KittyCommandError::Invalid));
    assert_eq!(KittyCommand::parse(b"i"), Err(KittyCommandError::Invalid));
    assert_eq!(KittyCommand::parse(b"i=99999999999"), Err(KittyCommandError::Invalid));
    assert_eq!(KittyCommand::parse(b"i=5,z=3,X=1").expect("valid").image_id, 5);
}

#[test]
fn delete_selectors_map_to_the_supported_subset() {
    // Each selector distinguishes keeping pixels from freeing them; d=c is unsupported.
    let by_id = KittyCommand::parse(b"a=d,d=i,i=2").expect("valid");
    assert_eq!((by_id.action, by_id.delete), (KittyAction::Delete, Some(KittyDelete::ById)));
    assert_eq!(
        KittyCommand::parse(b"a=d,d=I,i=2").expect("valid").delete,
        Some(KittyDelete::ByIdFree)
    );
    assert_eq!(
        KittyCommand::parse(b"a=d,d=c").expect("valid").delete,
        Some(KittyDelete::Unsupported)
    );
    // Without a selector a delete names every visible placement; no other action does.
    for (control, frees) in [
        ("a=d", Some(false)),
        ("a=d,d=a", Some(false)),
        ("a=d,d=A", Some(true)),
        ("a=d,d=i,i=2", None),
        ("a=d,d=c", None),
        ("a=p,i=2", None),
    ] {
        let command = KittyCommand::parse(control.as_bytes()).expect("valid");
        assert_eq!(command.deletes_visible(), frees, "{control}");
        let text = command.control_text();
        assert_eq!(KittyCommand::parse(text.as_bytes()).unwrap().delete, command.delete);
    }
}

#[test]
fn replies_follow_kittys_format_and_quiet_rules() {
    // Replies name the image (and placement when set); q=1 drops OK, q=2 drops all, no id drops all.
    let loud = KittyCommand::parse(b"i=31,p=4").expect("valid");
    assert_eq!(loud.reply("OK").expect("sent"), b"\x1b_Gi=31,p=4;OK\x1b\\".to_vec());
    let errors_only = KittyCommand::parse(b"i=31,q=1").expect("valid");
    assert!(errors_only.reply("OK").is_none());
    assert_eq!(errors_only.reply("EINVAL:x").expect("sent"), b"\x1b_Gi=31;EINVAL:x\x1b\\".to_vec());
    assert!(KittyCommand::parse(b"i=31,q=2").expect("valid").reply("EINVAL:x").is_none());
    assert!(KittyCommand::parse(b"a=q").expect("valid").reply("OK").is_none());
}

#[test]
fn only_transmits_and_queries_carry_image_data() {
    // Place and delete have no payload to stage.
    assert!(KittyCommand::parse(b"a=q").expect("valid").carries_image());
    assert!(KittyCommand::parse(b"a=T").expect("valid").carries_image());
    assert!(!KittyCommand::parse(b"a=p,i=1").expect("valid").carries_image());
    assert!(!KittyCommand::parse(b"a=d").expect("valid").carries_image());
}

#[test]
fn flag_values_outside_their_domain_are_invalid() {
    // m and U are 0 or 1 and q is 0 to 2; any other value is a malformed command, not a default.
    for control in [&b"m=2"[..], b"q=3", b"U=2"] {
        assert_eq!(KittyCommand::parse(control), Err(KittyCommandError::Invalid), "{control:?}");
    }
}
