use super::{NextCpuFrame, linux_cpu_frame_covered, next_cpu_frame};
use crate::window::cpu_first::frame_host::note_cpu_frame_rest;
use crate::window::state::rest::{REST_AFTER, SUSTAINED_TRIM_AFTER};
use crate::window::state::{Cover, Life, Rest, Sight};

#[test]
fn next_cpu_frame_requests_redraw_when_paced_and_not_idle() {
    assert_eq!(next_cpu_frame(true, true), NextCpuFrame::Idle);
    assert_eq!(next_cpu_frame(true, false), NextCpuFrame::Idle);
    assert_eq!(
        next_cpu_frame(false, true),
        NextCpuFrame::RequestRedraw,
        "Wayland CPU-first frame must request_redraw when not idle so frame callback delivers the follow-up redraw"
    );
    assert_eq!(next_cpu_frame(false, false), NextCpuFrame::Backoff);
}

#[test]
fn minimized_or_hidden_x11_expose_skips_and_does_not_emit_rest_drew() {
    let seen = Life::Shown { sight: Sight::Seen };
    let occluded = Life::Shown { sight: Sight::Seen.step(Cover::System, true) };
    let mut rest = Rest::default();
    let t0 = crate::time::now();

    // Minimized or hidden windows always skip as covered even with a pending X11 Expose.
    for (life, minimized) in [
        (seen, true),
        (occluded, true),
        (Life::Hidden { at: 1 }, false),
        (Life::Unopened, false),
        (Life::Finished, false),
    ] {
        assert!(linux_cpu_frame_covered(life, minimized, true));
        assert!(linux_cpu_frame_covered(life, minimized, false));
        // Skipped frames never present and must not emit `RestEvent::Drew`.
        assert!(!note_cpu_frame_rest(&mut rest, false, false, t0, false));
        assert_eq!(rest, Rest::Rested);
    }

    // Occluded shown window skips without Expose, but draws and arms Rest when X11 exposes it.
    assert!(linux_cpu_frame_covered(occluded, false, false));
    assert!(!linux_cpu_frame_covered(occluded, false, true));
    assert!(!linux_cpu_frame_covered(seen, false, false));
    assert!(note_cpu_frame_rest(&mut rest, false, true, t0, false));
    assert_eq!(
        rest,
        Rest::Drawing {
            due: t0 + REST_AFTER,
            soft_due: t0 + SUSTAINED_TRIM_AFTER,
        }
    );
}

#[test]
fn hidden_x11_cpu_open_stays_unopened_with_zero_redraw_until_reveal() {
    use super::CpuOpen;
    use crate::window::CpuFirst;
    use crate::window::state::{Found, Reveal, RevealEffect, found_for_window};

    assert!(CpuFirst::linux_can_open_on_cpu(false, false));
    assert!(!CpuFirst::linux_can_open_on_cpu(false, true));

    let open = CpuOpen { built: false, visible: false, own_frame: false };
    assert!(!open.visible);

    // Hidden X11 CPU-first startup leaves `host.life` at `Life::Unopened` and emits no redraw.
    let mut life = Life::Unopened;
    let mut rest = Rest::default();
    let t0 = crate::time::now();
    assert!(!life.shown());
    assert!(linux_cpu_frame_covered(life, false, false));
    assert!(linux_cpu_frame_covered(life, false, true));
    assert!(!note_cpu_frame_rest(&mut rest, false, false, t0, false));
    assert_eq!(rest, Rest::Rested);

    // Existing hidden X11 CPU window resolves as `Found::Hidden`, never `Found::Missing`.
    let found = found_for_window(life, false, false);
    assert_eq!(found, Found::Hidden { minimized: false });

    // `Reveal::Show` orders the window in, marks it shown/live, and schedules a redraw without focus.
    let show_effects: Vec<_> = Reveal::Show.effects(found).into_iter().collect();
    assert!(show_effects.contains(&RevealEffect::OrderIn { focus: false }));
    assert!(show_effects.contains(&RevealEffect::Shown { live: true }));
    assert!(show_effects.contains(&RevealEffect::Redraw));
    assert!(!show_effects.contains(&RevealEffect::Focus));
    assert!(!show_effects.contains(&RevealEffect::Create));

    // `Reveal::Open` also orders in, marks shown/live, focuses, and schedules a redraw.
    let open_effects: Vec<_> = Reveal::Open.effects(found).into_iter().collect();
    assert!(open_effects.contains(&RevealEffect::OrderIn { focus: false }));
    assert!(open_effects.contains(&RevealEffect::Shown { live: true }));
    assert!(open_effects.contains(&RevealEffect::Focus));
    assert!(open_effects.contains(&RevealEffect::Redraw));
    assert!(!open_effects.contains(&RevealEffect::Create));

    // Once `Shown { live: true }` transitions `life.show()`, CPU frames paint and arm Rest.
    assert!(life.show());
    assert!(!linux_cpu_frame_covered(life, false, false));
    assert!(note_cpu_frame_rest(&mut rest, false, true, t0, false));
    assert_eq!(
        rest,
        Rest::Drawing {
            due: t0 + REST_AFTER,
            soft_due: t0 + SUSTAINED_TRIM_AFTER,
        }
    );
}
