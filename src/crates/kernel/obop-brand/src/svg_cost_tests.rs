//! What the strict SVG reader costs on the largest input it will look at (D111, docs/spec/branding.md
//! section 8): the limit is 256 KiB, sixteen times what it was, and the reader runs on text that
//! anyone who can reach `configure` supplies. The tests here hold two things. Every shape of hostile
//! input at the size of the limit is answered, accepted or refused for the reason that fits it, in a
//! time that is far inside a generous ceiling; and the work grows with the size and no faster (a
//! file at the limit against the same shape at an eighth of it). The ceilings of time are generous
//! on purpose, because a test of wall-clock time is only as good as the machine it runs on; the
//! figures of the decision record come from `measure_the_cost_of_the_largest_inputs` (see its
//! comment), and the repository's other limits are counted ones.

use crate::logo::Logo;
use crate::refusal::Refusal;
use crate::svg::{MAX_BYTES, MAX_ELEMENTS, MAX_LIST_BYTES, MAX_REFUSALS, canonical, parse};
use std::hint::black_box;
use std::time::{Duration, Instant};

const NS: &str = "http://www.w3.org/2000/svg";

/// How long one shape may take in all (read, print, read back and the reader's own refill of a
/// logo), in the unoptimised test profile on a shared machine. The slowest shape took 0.42 s in that
/// profile on the machine of the decision record (D111); the ceiling is more than ten times that, so
/// that a slow or busy machine does not fail the test, and a reader that did far more work than it
/// reads still does.
const BUDGET: Duration = Duration::from_secs(5);

/// What a shape must come to.
#[derive(Clone, Copy)]
enum Outcome {
    /// Accepted, and its canonical text is accepted again unchanged.
    Accepted,
    /// Refused, with a reason that contains this text.
    Refused(&'static str),
}

struct Shape {
    name: &'static str,
    input: String,
    outcome: Outcome,
}

fn root(body: &str) -> String {
    format!("<svg xmlns=\"{NS}\" viewBox=\"0 0 64 64\">{body}</svg>")
}

/// `head`, then `unit` as many times as the file may hold, then `tail`: a file as near to `target`
/// bytes as whole units allow, and never longer.
fn filled(head: &str, unit: &str, tail: &str, target: usize) -> String {
    let n = (target - head.len() - tail.len()) / unit.len();
    let mut s = String::with_capacity(target);
    s.push_str(head);
    for _ in 0..n {
        s.push_str(unit);
    }
    s.push_str(tail);
    assert!(s.len() <= target);
    s
}

/// The shapes, each at the limit of the size (a few bytes under it, by whole units), at the sizes
/// `target` and `list` allow.
fn shapes(target: usize, list: usize) -> Vec<Shape> {
    let svg_open = "<svg viewBox=\"0 0 1 1\">";
    let one = |name: &'static str, input: String, outcome: Outcome| Shape {
        name,
        input,
        outcome,
    };
    // One compound path of a whole wordmark: the longest list that the limit lets through once
    // it is written out (a unit is four bytes on input, `l1 1`, and six on output, ` l 1 1`).
    let longest_path = {
        let units = (list - 16) / 6;
        let mut d = String::from("M0 0");
        for _ in 0..units {
            d.push_str("l1 1");
        }
        root(&format!("<path d=\"{d}\"/>"))
    };
    // The most elements, each a shape of the kind a logo has, in groups four deep.
    let most_elements = {
        let path = "<path d=\"M 10 10 L 20 20 L 30 10 Z\" fill=\"#336699\" stroke=\"#112233\" stroke-width=\"1.5\"/>";
        let n = target / 128;
        assert!(n >= MAX_ELEMENTS || target < MAX_BYTES, "{n}");
        let inner = path.repeat(n.min(MAX_ELEMENTS) - 4);
        root(&format!("<g><g><g><g>{inner}</g></g></g></g>"))
    };
    // Two lists of `.5`, which print twice as long as they are read: the file is half the limit
    // and its canonical text a little under it (`<path d="M` and `"/>` are 13 bytes, and each
    // number four more, ` 0.5`).
    let two_compact_lists = {
        // An even count: a moveto and then pairs.
        let n = (target - 200) / 8 / 2 * 2;
        let d = format!("M{}", ".5".repeat(n));
        root(&format!("<path d=\"{d}\"/><path d=\"{d}\"/>"))
    };
    // One element of 31 attributes, each of them a value as long as the file allows.
    let wide_element = {
        let value = "x".repeat((target - 400) / 31);
        let attributes: String = (0..31).map(|i| format!(" a{i}=\"{value}\"")).collect();
        format!("{svg_open}<g{attributes}/></svg>")
    };
    // One list of `.5` that prints longer than the limit of a list, though it is read under it.
    let compact_that_prints_too_long = {
        let n = list / 3;
        root(&format!("<path d=\"M{}\"/>", ".5".repeat(n)))
    };
    vec![
        // Accepted, at the limits.
        one("one compound path", longest_path, Outcome::Accepted),
        one("the most elements", most_elements, Outcome::Accepted),
        one("two compact lists", two_compact_lists, Outcome::Accepted),
        // Refused for the size of what is written out.
        one(
            "a compact list that prints too long",
            compact_that_prints_too_long,
            Outcome::Refused("128 KiB"),
        ),
        // Refused by the reader before the rules: nesting, elements, attributes.
        one(
            "opening tags without end",
            filled(svg_open, "<g>", "", target),
            Outcome::Refused("nested more than 16 deep"),
        ),
        one(
            "empty elements without end",
            filled(svg_open, "<path d=\"M0 0\"/>", "</svg>", target),
            Outcome::Refused("2048"),
        ),
        one(
            "elements of 32 attributes",
            filled(
                svg_open,
                &format!("<g{}/>", " a=\"1\"".repeat(32)),
                "</svg>",
                target,
            ),
            Outcome::Refused("not allowed"),
        ),
        one(
            "an element of long attributes",
            wide_element,
            Outcome::Refused("not allowed"),
        ),
        // Markup the subset has no use for, as many times as fits.
        one(
            "comments",
            filled(svg_open, "<!---->", "</svg>", target),
            Outcome::Refused("comment"),
        ),
        one(
            "processing instructions",
            filled(svg_open, "<?a?>", "</svg>", target),
            Outcome::Refused("processing instruction"),
        ),
        one(
            "CDATA sections",
            filled(svg_open, "<![CDATA[x]]>", "</svg>", target),
            Outcome::Refused("CDATA"),
        ),
        one(
            "text",
            filled(svg_open, "x", "</svg>", target),
            Outcome::Refused("text outside"),
        ),
        one(
            "text of two-byte characters",
            filled(svg_open, "\u{e9}", "</svg>", target),
            Outcome::Refused("text outside"),
        ),
        one(
            "entities",
            filled(svg_open, "&amp;", "</svg>", target),
            Outcome::Refused("entity"),
        ),
        one(
            "a billion laughs",
            format!(
                "<!DOCTYPE svg [<!ENTITY a \"aaaaaaaaaa\">{}]>{}",
                "<!ENTITY b \"&a;&a;&a;&a;&a;&a;&a;&a;&a;&a;\">".repeat((target - 100) / 45),
                root("&b;")
            ),
            Outcome::Refused("DOCTYPE"),
        ),
        // One value of the whole file's length.
        one(
            "an attribute value that is never closed",
            filled("<svg viewBox=\"", "a", "", target),
            Outcome::Refused("not closed"),
        ),
        one(
            "a number of digits in a path",
            filled(
                "<svg viewBox=\"0 0 1 1\"><path d=\"M",
                "1",
                "\"/></svg>",
                list,
            ),
            Outcome::Refused("24 characters"),
        ),
        one(
            "a number of digits in the viewBox",
            filled("<svg viewBox=\"", "1", "\"/>", target),
            Outcome::Refused("24 characters"),
        ),
        one(
            "a viewBox of numbers",
            filled("<svg viewBox=\"", "1 ", "\"/>", target),
            Outcome::Refused("exactly four"),
        ),
        one(
            "a transform of numbers",
            filled(
                &format!("{svg_open}<g transform=\"translate("),
                "1 ",
                ")\"/></svg>",
                target,
            ),
            Outcome::Refused("1 or 2 numbers"),
        ),
        one(
            "a paint of letters",
            filled(
                &format!("{svg_open}<path d=\"M0 0\" fill=\""),
                "a",
                "\"/></svg>",
                target,
            ),
            Outcome::Refused("not #rgb"),
        ),
        one(
            "a path of closepaths",
            filled(
                &format!("{svg_open}<path d=\"M0 0"),
                "Z",
                "\"/></svg>",
                list,
            ),
            Outcome::Refused("KiB"),
        ),
        one(
            "a path over the limit of a list",
            filled(
                &format!("{svg_open}<path d=\"M0 0"),
                "l1 1",
                "\"/></svg>",
                target,
            ),
            Outcome::Refused("128 KiB"),
        ),
        one(
            "arc flags",
            filled(
                &format!("{svg_open}<path d=\"M0 0A"),
                "1 1 0 0 1 1 1 ",
                "\"/></svg>",
                list,
            ),
            Outcome::Accepted,
        ),
    ]
}

/// What the reader of the brand does with a stored artwork each time it refills (at most once in two
/// seconds in a process): `Logo::resolve`, which reads the text, prints it, hashes what it prints,
/// and `inline`, which the pages of the OAuth flow ask for.
fn refill(shape: &Shape) -> Duration {
    let started = Instant::now();
    let logo = Logo::resolve(&shape.input, "Name", None);
    black_box(logo.served().len());
    black_box(logo.inline(28).len());
    started.elapsed()
}

/// What one shape costs and comes to: the reading, the printing and reading of the print, and the
/// refill of a logo that follows. Returns the time, and the refusals when there are some.
fn run(shape: &Shape) -> (Duration, Result<usize, Vec<Refusal>>) {
    let started = Instant::now();
    let result = match parse(shape.input.as_bytes()) {
        Ok(svg) => {
            let printed = svg.print();
            let again = canonical(printed.as_bytes())
                .unwrap_or_else(|r| panic!("{}: the print was refused: {r:?}", shape.name));
            assert_eq!(again, printed, "{}: the printer is idempotent", shape.name);
            Ok(printed.len())
        }
        Err(r) => Err(r),
    };
    black_box(refill(shape));
    (started.elapsed(), result)
}

#[test]
fn every_hostile_shape_at_the_limit_is_answered_in_bounded_time() {
    let all = shapes(MAX_BYTES, MAX_LIST_BYTES);
    assert!(all.len() >= 20, "{} shapes", all.len());
    for shape in &all {
        // Each is at the limit of the size, not far under it (the shapes that are a list say so).
        assert!(
            shape.input.len() <= MAX_BYTES,
            "{}: {} bytes",
            shape.name,
            shape.input.len()
        );
        let (took, result) = run(shape);
        assert!(
            took < BUDGET,
            "{}: {took:?} for {} bytes",
            shape.name,
            shape.input.len()
        );
        match (shape.outcome, &result) {
            (Outcome::Accepted, Ok(_)) => {}
            (Outcome::Refused(named), Err(r)) => {
                assert!(
                    r.iter().any(|r| r.message.contains(named)),
                    "{}: no reason names {named:?}: {:?}",
                    shape.name,
                    r.iter().map(|r| &r.message).collect::<Vec<_>>()
                );
                // A hostile file cannot make a long answer, in the number of reasons or in each.
                assert!(
                    r.len() <= MAX_REFUSALS,
                    "{}: {} reasons",
                    shape.name,
                    r.len()
                );
                for reason in r {
                    assert!(
                        reason.message.len() < 500,
                        "{}: a reason of {} bytes",
                        shape.name,
                        reason.message.len()
                    );
                }
            }
            (Outcome::Accepted, Err(r)) => panic!(
                "{}: refused: {:?}",
                shape.name,
                r.iter().map(|r| &r.message).collect::<Vec<_>>()
            ),
            (Outcome::Refused(named), Ok(_)) => {
                panic!("{}: accepted, but should be refused ({named})", shape.name)
            }
        }
    }
    // The shapes that must be accepted are at the size that matters: the longest list the limit
    // lets through, and the most elements.
    let wordmark = all
        .iter()
        .find(|s| s.name == "one compound path")
        .unwrap()
        .input
        .len();
    assert!(wordmark > MAX_LIST_BYTES / 2, "{wordmark} bytes");
    let (_, elements) = run(all.iter().find(|s| s.name == "the most elements").unwrap());
    assert!(elements.is_ok());
}

/// The smallest of a few runs, so that a pause of the machine in the middle of one is not counted.
fn best_of(runs: usize, shape: &Shape) -> Duration {
    (0..runs)
        .map(|_| run(shape).0)
        .min()
        .expect("at least one run")
}

#[test]
fn the_work_grows_with_the_size_and_no_faster() {
    // The shapes that make the reader go over every byte of the file, at an eighth of the limit and
    // at the limit. A linear reader takes eight times as long; one that went back over what it had
    // read would take sixty-four times, and this fails it with room to spare for a noisy machine.
    let small = shapes(MAX_BYTES / 8, MAX_LIST_BYTES / 8);
    let large = shapes(MAX_BYTES, MAX_LIST_BYTES);
    for name in [
        "one compound path",
        "two compact lists",
        "comments",
        "processing instructions",
        "CDATA sections",
        "text",
        "text of two-byte characters",
        "entities",
        "an attribute value that is never closed",
        "a number of digits in the viewBox",
        "a viewBox of numbers",
        "a transform of numbers",
        "a paint of letters",
        "a path of closepaths",
        "an element of long attributes",
        "arc flags",
    ] {
        let a = small.iter().find(|s| s.name == name).expect(name);
        let b = large.iter().find(|s| s.name == name).expect(name);
        assert!(b.input.len() > 4 * a.input.len(), "{name}");
        let (fast, slow) = (best_of(5, a), best_of(5, b));
        assert!(
            slow <= 40 * fast + Duration::from_millis(100),
            "{name}: {} bytes took {fast:?} and {} bytes took {slow:?}",
            a.input.len(),
            b.input.len()
        );
    }
}

/// Prints what each shape costs, to put in the decision record: a number of runs of each, the best
/// and the mean, with the size of the input and what came of it. Not run by default; run it in the
/// optimised profile for the figures of a server, and in the test profile for those of CI:
///
/// `cargo test -p obop-brand --release -- --ignored --nocapture measure_the_cost_of_the_largest_inputs`
#[test]
#[ignore = "a measurement, not a check"]
fn measure_the_cost_of_the_largest_inputs() {
    let all = shapes(MAX_BYTES, MAX_LIST_BYTES);
    println!(
        "{:<42} {:>9} {:>10} {:>10} {:>10}  outcome",
        "shape", "bytes in", "all, best", "all, mean", "refill"
    );
    for shape in &all {
        let runs = 20;
        let mut times: Vec<Duration> = Vec::new();
        let mut last = None;
        for _ in 0..runs {
            let (took, result) = run(shape);
            times.push(took);
            last = Some(result);
        }
        let best = times.iter().min().copied().unwrap();
        let mean = times.iter().sum::<Duration>() / runs;
        let refill = (0..runs).map(|_| refill(shape)).min().unwrap();
        let outcome = match last.unwrap() {
            Ok(n) => format!("accepted, {n} bytes printed"),
            Err(r) => format!(
                "refused: {}",
                r[0].message.chars().take(60).collect::<String>()
            ),
        };
        println!(
            "{:<42} {:>9} {:>10.2?} {:>10.2?} {:>10.2?}  {outcome}",
            shape.name,
            shape.input.len(),
            best,
            mean,
            refill
        );
    }
    // The refill of a logo by the size of an artwork of the ordinary kind: the work is linear.
    println!("\n{:>12} {:>12} {:>10}", "bytes in", "bytes out", "refill");
    for kib in [16, 32, 64, 128, 256] {
        let input = artwork_of_about(kib * 1024 * 3 / 4);
        let shape = Shape {
            name: "an artwork",
            input,
            outcome: Outcome::Accepted,
        };
        let (_, result) = run(&shape);
        let refill = (0..20).map(|_| refill(&shape)).min().unwrap();
        println!(
            "{:>12} {:>12} {:>10.2?}",
            shape.input.len(),
            result
                .map(|n| n.to_string())
                .unwrap_or_else(|_| "refused".into()),
            refill
        );
    }
}

/// An artwork of the ordinary kind, about `bytes` long once printed: paths of a hundred points each
/// with coordinates of two decimals, in the form the printer writes.
fn artwork_of_about(bytes: usize) -> String {
    let mut svg = format!("<svg xmlns=\"{NS}\" viewBox=\"0 0 512 512\">");
    let mut i = 0usize;
    while svg.len() < bytes {
        let mut d = String::new();
        for k in 0..100usize {
            let a = i as f64 * 0.07 + k as f64 * 0.0628;
            let r = 40.0 + 200.0 * (k as f64 * 0.0314).sin();
            let (x, y) = (256.0 + r * a.cos(), 256.0 + r * a.sin());
            d.push_str(&format!(
                "{} {x:.2} {y:.2} ",
                if k == 0 { "M" } else { "L" }
            ));
        }
        d.push('Z');
        svg.push_str(&format!(
            "<path d=\"{d}\" fill=\"#{:02x}{:02x}{:02x}\"/>",
            40 + (i * 7) % 200,
            60 + (i * 13) % 180,
            90 + (i * 29) % 150
        ));
        i += 1;
    }
    svg.push_str("</svg>");
    svg
}
