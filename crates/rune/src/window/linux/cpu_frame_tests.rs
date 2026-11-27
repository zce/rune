use super::{NextCpuFrame, next_cpu_frame};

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
