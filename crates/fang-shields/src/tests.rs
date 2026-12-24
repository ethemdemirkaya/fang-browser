use super::*;

const RULES: &str = "[Adblock Plus 2.0]
! Title: Test
! Expires: 2 days
||ads.test^$third-party
||tracker.test^
||own.test/ads/
/banner.$image
@@||tracker.test/needed.js
||app.test^$removeparam=ref
||danger.test^$document
##.ad-box
##.common > .ad
###ad-top
a.test##.sidebar-ad
a.test##.x{} body{display:none}
a.test#@#.ad-box
@@||quiet.test^$generichide
";

fn url(text: &str) -> Url {
    Url::parse(text).unwrap()
}

fn shields() -> Shields {
    let shields = Shields::default();
    shields.load([RULES.to_owned()]).unwrap();
    shields
}

fn ask(shields: &Shields, kind: Kind, text: &str, top: &str) -> Decision {
    let top = url(top);
    shields.decide(&Request {
        url: &url(text),
        top: &top,
        source: (kind != Kind::Document).then_some(&top),
        kind,
        method: "GET",
    })
}

fn open(shields: &Shields, text: &str) -> Decision {
    ask(shields, Kind::Document, text, text)
}

#[test]
fn blocks_by_kind_and_party() {
    let shields = shields();
    let script = |text| ask(&shields, Kind::Script, text, "https://a.test/");
    assert_eq!(script("https://x.ads.test/1.js"), Decision::Block);
    assert_eq!(script("https://tracker.test/1.js"), Decision::Block);
    assert_eq!(script("https://tracker.test/needed.js"), Decision::Allow);
    assert_eq!(script("https://b.test/banner.js"), Decision::Allow);
    let image = |text| ask(&shields, Kind::Image, text, "https://a.test/");
    assert_eq!(image("https://b.test/banner.png"), Decision::Block);
    let own = |text| ask(&shields, Kind::Script, text, "https://www.ads.test/");
    assert_eq!(own("https://ads.test/1.js"), Decision::Allow);
    assert_eq!(open(&shields, "https://ads.test/"), Decision::Allow);
    assert_eq!(open(&shields, "https://danger.test/"), Decision::Block);
}

#[test]
fn leaves_own_files_unless_aggressive() {
    let shields = shields();
    let ask = || {
        let own = "https://own.test/ads/1.js";
        ask(&shields, Kind::Script, own, "https://own.test/")
    };
    assert_eq!(ask(), Decision::Allow);
    let mut settings = shields.settings();
    settings.blocking = Blocking::Aggressive;
    shields.set_settings(settings.clone());
    assert_eq!(ask(), Decision::Block);
    settings.blocking = Blocking::Off;
    shields.set_settings(settings);
    assert_eq!(ask(), Decision::Allow);
}

#[test]
fn counts_and_turns_off_by_site() {
    let shields = shields();
    let ask = |top: &str| ask(&shields, Kind::Script, "https://tracker.test/", top);
    ask("https://a.test/");
    ask("https://www.a.test/2");
    ask("https://b.test/");
    let a = url("https://a.test/");
    assert_eq!((shields.blocked(), shields.blocked_on(&a)), (3, 2));
    shields.start_page(&a);
    assert_eq!((shields.blocked(), shields.blocked_on(&a)), (3, 0));

    shields.set_enabled(&url("https://www.a.test/"), false);
    assert_eq!(ask("https://a.test/"), Decision::Allow);
    assert_eq!(ask("https://b.test/"), Decision::Block);
    assert_eq!(open(&shields, "http://a.test/?fbclid=1"), Decision::Allow);
    assert_eq!(shields.disabled_sites(), ["a.test"]);
    shields.set_enabled(&a, true);
    assert_eq!(ask("https://a.test/"), Decision::Block);
    for i in 0..MAX_COUNTERS + 10 {
        ask(&format!("https://s{i}.test/"));
    }
    assert_eq!(shields.counts().sites.len(), MAX_COUNTERS);
}

#[test]
fn cleans_addresses() {
    let shields = shields();
    let to = |text: &str| Decision::Replace(url(text));
    let page = |text| open(&shields, text);
    assert_eq!(page("https://a.test/?q=1"), Decision::Allow);
    // Bounce, tracking and http in one step.
    let bounce = "https://l.facebook.com/l.php?u=http%3A%2F%2Fa.test%2F%3Futm_source%3Dx";
    assert_eq!(page(bounce), to("https://a.test/"));
    // Rules of a list.
    assert_eq!(
        page("https://app.test/?ref=1&b=2"),
        to("https://app.test/?b=2")
    );

    // Links inside a site keep their parameters, and forms keep everything.
    let from = url("https://a.test/");
    let link = url("https://a.test/?gclid=1");
    let mut request = Request {
        url: &link,
        top: &from,
        source: Some(&from),
        kind: Kind::Document,
        method: "GET",
    };
    assert_eq!(shields.decide(&request), Decision::Allow);
    request.source = None;
    assert_eq!(shields.decide(&request), to("https://a.test/"));
    request.method = "POST";
    assert_eq!(shields.decide(&request), Decision::Allow);
}

#[test]
fn upgrades_to_https() {
    let shields = shields();
    let old = "http://old.test/";
    assert_eq!(
        open(&shields, old),
        Decision::Replace(url("https://old.test/"))
    );
    let image = |top| ask(&shields, Kind::Image, old, top);
    assert_eq!(
        image("https://a.test/"),
        Decision::Replace(url("https://old.test/"))
    );
    // On an insecure page the image could be meant to be insecure.
    assert_eq!(image("http://a.test/"), Decision::Allow);
    shields.allow_http(&url(old));
    assert_eq!(open(&shields, old), Decision::Allow);
}

#[test]
fn hides_elements() {
    let shields = shields();
    let page = shields.cosmetics(&url("https://www.a.test/"));
    // The damaged rule is not among them.
    assert_eq!(page.hide, [".sidebar-ad"]);
    let names = |cosmetics| shields.hide_by_name(cosmetics, ["ad-box", "x"], ["ad-top"]);
    assert_eq!(names(&page), ["#ad-top"]);
    let other = shields.cosmetics(&url("https://b.test/"));
    assert_eq!(names(&other).len(), 2);
    let quiet = shields.cosmetics(&url("https://quiet.test/"));
    assert!(!quiet.generic && names(&quiet).is_empty());
    assert_eq!(
        hiding_css(&page.hide),
        ".sidebar-ad { display: none !important; }\n"
    );
    shields.set_enabled(&url("https://a.test/"), false);
    assert!(shields.cosmetics(&url("https://a.test/")).hide.is_empty());
}

#[test]
fn updates_all_or_nothing() {
    let shields = shields();
    let blocks = || {
        let ad = "https://ads.test/";
        ask(&shields, Kind::Image, ad, "https://a.test/") == Decision::Block
    };
    let broken = shields.update(LISTS, |list| match list.name {
        "EasyList" => Ok("! Title: x\n||new.test^\n".to_owned()),
        _ => Err("no network"),
    });
    assert!(matches!(broken, Err(ListError::Download(name, _)) if name == "EasyPrivacy"));
    for page in ["<!DOCTYPE html>", "", "Please log in"] {
        let result = shields.update(&LISTS[..1], |_| Ok::<_, String>(page.to_owned()));
        assert!(result.is_err());
    }
    assert!(blocks());

    let saved = shields.save().unwrap();
    shields
        .update(&LISTS[..1], |_| Ok::<_, String>("! nothing".into()))
        .unwrap();
    assert!(!blocks());
    assert_eq!(shields.restore(&saved[..50]), Err(ListError::DamagedData));
    shields.restore(&saved).unwrap();
    assert!(blocks());
    assert_eq!(update_interval(RULES).as_secs(), 2 * 24 * 60 * 60);
}
