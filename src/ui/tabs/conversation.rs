use crate::backend::clipboard::PastedAttachment;
use crate::backend::BackendServices;
use crate::events::{PttMode, UiEvent};
use crate::logic::executor;
use crate::logic::harness::{self, ParsedInput};
use crate::logic::router::{
    active_session_id as resolve_store_active_id, convo_remember_in_session, session_create,
    session_delete, session_switch, RouterSurface,
};
use crate::state::{ChatSession, ConvoEntry, Settings};
use crate::ui::companion::{CompanionMood, CompanionRenderer, CompanionState};
use crate::ui::d2d::{Color, D2dEngine, Rect, TextStyle};
use crate::ui::icons::IconId;
use crate::ui::widgets::{
    append_unique_attachments, draw_attachment_chips, draw_pill_btn, CursorKind, HitRegistry,
    ScrollState, TextInputState, TextInputStyle, UiInput,
};
use std::sync::atomic::Ordering;

#[derive(Default)]
pub struct ConvoTabState {
    pub input: TextInputState,
    pub attachments: Vec<PastedAttachment>,
    pub scroll: ScrollState,
    pub last_len: usize,
    pub last_thinking: bool,
    pub last_live_cmd: String,
    pub scroll_pending_bottom: bool,
    pub sessions_open: bool,
    pub sessions_scroll: ScrollState,
    pub next_run_id: u64,
}

#[allow(clippy::too_many_arguments)]
pub fn draw_conversation(
    d2d: &mut D2dEngine,
    hits: &mut HitRegistry,
    notch_rect: Rect,
    settings: &Settings,
    custom_photo: &str,
    entries: &[ConvoEntry],
    sessions: &[ChatSession],
    active_session_id: &str,
    thinking: bool,
    live_cmd: &str,
    live_running: bool,
    live_ok: Option<bool>,
    voice_live: bool,
    state: &mut ConvoTabState,
    comp_renderer: &mut CompanionRenderer,
    comp_state: &mut CompanionState,
    svc: &BackendServices,
    input: &UiInput,
) {
    state.input.multiline = true;
    state.input.rich_paste = true;

    let inp_txt_st = TextStyle::default()
        .size(11.5)
        .color(Color::white(0.92))
        .line_height(16.0);
    let full_bar_w = (notch_rect.w - 32.0).max(120.0);
    let inp_avail_w = (full_bar_w - 34.0).max(60.0);
    let inp_h = state.input.measure_composer_height(
        d2d,
        inp_avail_w,
        14.0,
        62.0,
        &inp_txt_st,
        30.0,
        76.0,
    );
    let att_h = if !state.attachments.is_empty() { 34.0 } else { 0.0 };

    let bar = Rect::new(
        notch_rect.x + 16.0,
        notch_rect.bottom() - 12.0 - inp_h,
        full_bar_w,
        inp_h,
    );

    // Top Session Bar (left-aligned to stay clear of Island top-right privacy LEDs)
    let active_sess = sessions
        .iter()
        .find(|s| s.id == active_session_id)
        .or_else(|| sessions.first());
    let active_title = active_sess
        .map(|s| s.title.as_str())
        .filter(|s| !s.trim().is_empty())
        .unwrap_or("Main");
    let hdr_y = notch_rect.y + 40.0;
    let sess_lbl = format!("{}  ▾", active_title);
    let sess_st = TextStyle::default().size(10.5).semibold().nowrap();
    let (sw, _) = d2d.measure_text(&sess_lbl, 190.0, &sess_st);
    let sess_w = (sw + 20.0).clamp(84.0, 210.0);
    let sess_btn_r = Rect::new(notch_rect.x + 16.0, hdr_y, sess_w, 22.0);
    let sbh = hits.register(
        "convo_sess_btn",
        sess_btn_r,
        CursorKind::Pointer,
        Some("Select or switch chat session".to_string()),
        input,
    );
    d2d.fill_rounded_rect(
        sess_btn_r,
        11.0,
        Color::white(if state.sessions_open || sbh.hovered { 0.14 } else { 0.08 }),
    );
    d2d.stroke_rounded_rect(
        sess_btn_r,
        11.0,
        1.0,
        Color::white(if state.sessions_open { 0.28 } else { 0.12 }),
    );
    d2d.draw_text(
        &sess_lbl,
        sess_btn_r.inset(10.0, 0.0),
        &sess_st.clone().color(Color::white(0.90)).vcenter().ellipsis(),
    );
    if sbh.clicked {
        state.sessions_open = !state.sessions_open;
    }

    let new_btn_r = Rect::new(sess_btn_r.right() + 6.0, hdr_y, 62.0, 22.0);
    if draw_pill_btn(
        d2d,
        hits,
        "convo_sess_new",
        new_btn_r,
        "+ New",
        false,
        None,
        input,
    ) {
        let _ = session_create(&svc.store, Some(&svc.ui), None);
        state.sessions_open = false;
        state.scroll_pending_bottom = true;
    }

    let mut resume_clicked = false;
    if !thinking && active_sess.and_then(|s| s.interrupted.as_ref()).is_some() {
        let res_r = Rect::new(new_btn_r.right() + 6.0, hdr_y, 84.0, 22.0);
        if draw_pill_btn(
            d2d,
            hits,
            "convo_resume_btn",
            res_r,
            "↻ Resume",
            true,
            Some(Color::rgb(56, 189, 248)),
            input,
        ) {
            resume_clicked = true;
        }
    }

    // Unboxed message stream sitting directly on #0b0b0d
    let area_top = notch_rect.y + 66.0;
    let area = Rect::new(
        notch_rect.x + 16.0,
        area_top,
        notch_rect.w - 32.0,
        (bar.y - att_h - 8.0 - area_top).max(60.0),
    );

    let stable_area_w = (560.0_f32 - 32.0).max(200.0);
    let max_bubble_w = (area.w * 0.78).max(120.0);
    let wrap_bubble_w = (stable_area_w * 0.78).max(max_bubble_w);
    let b_style = TextStyle::default().size(11.5).line_height(15.5);
    let mut bubbles: Vec<(bool, Rect, &str, &str, Option<bool>)> =
        Vec::with_capacity(entries.len());
    let mut y_acc = 4.0f32;
    for e in entries {
        let is_user = e.role == "user";
        if !is_user && !e.cmd.is_empty() {
            y_acc += 26.0;
        }
        let (tw, th) = d2d.measure_text(&e.text, wrap_bubble_w - 26.0, &b_style);
        let bw = (tw + 28.0).clamp(48.0, max_bubble_w);
        let bh = (th + 14.0).max(28.0);
        let bx = if is_user { area.w - bw - 8.0 } else { 0.0 };
        bubbles.push((
            is_user,
            Rect::new(area.x + bx, y_acc, bw, bh),
            &e.text,
            &e.cmd,
            e.cmd_ok,
        ));
        y_acc += bh + 8.0;
    }
    if thinking {
        y_acc += 34.0;
    }

    if entries.len() != state.last_len
        || thinking != state.last_thinking
        || live_cmd != state.last_live_cmd
    {
        state.last_len = entries.len();
        state.last_thinking = thinking;
        state.last_live_cmd = live_cmd.to_string();
        state.scroll_pending_bottom = true;
    }

    state.scroll.update_bounds(area.h, y_acc, input);
    if state.scroll_pending_bottom {
        state.scroll.scroll_to_end();
        state.scroll_pending_bottom = false;
    }
    state.scroll.handle_wheel(area, false, input);

    if entries.is_empty() && !thinking {
        d2d.draw_text(
            "Start a conversation or type /help",
            area,
            &TextStyle::default()
                .size(12.0)
                .color(Color::white(0.32))
                .center()
                .vcenter(),
        );
    } else {
        d2d.push_clip_rect(area);
        for (is_user, rel_r, txt, cmd, cmd_ok) in bubbles {
            let br = Rect::new(rel_r.x, area.y + rel_r.y - state.scroll.offset, rel_r.w, rel_r.h);
            if !is_user && !cmd.is_empty() {
                let pr = Rect::new(
                    area.x,
                    br.y - 26.0,
                    max_bubble_w.min(area.w - 16.0),
                    22.0,
                );
                if pr.bottom() >= area.y && pr.y <= area.bottom() {
                    d2d.fill_rounded_rect(pr, 8.0, Color::rgb(20, 20, 24));
                    d2d.stroke_rounded_rect(pr, 8.0, 1.0, Color::white(0.08));
                    d2d.draw_text(
                        &format!("$ {}", cmd),
                        Rect::new(pr.x + 8.0, pr.y, pr.w - 72.0, pr.h),
                        &TextStyle::default()
                            .size(10.0)
                            .mono()
                            .color(Color::white(0.84))
                            .vcenter()
                            .ellipsis(),
                    );
                    let ok_flag = cmd_ok.unwrap_or(true);
                    d2d.draw_text(
                        if ok_flag { "✓ Done" } else { "× Failed" },
                        Rect::new(pr.right() - 62.0, pr.y, 54.0, pr.h),
                        &TextStyle::default()
                            .size(10.0)
                            .semibold()
                            .color(if ok_flag {
                                Color::rgb(52, 211, 153)
                            } else {
                                Color::rgb(248, 113, 113)
                            })
                            .right()
                            .vcenter(),
                    );
                }
            }
            if br.bottom() < area.y || br.y > area.bottom() {
                continue;
            }
            if is_user {
                d2d.fill_rounded_rect(br, 12.0, Color::white(0.11));
                d2d.stroke_rounded_rect(br, 12.0, 1.0, Color::white(0.08));
            } else {
                d2d.fill_rounded_rect(br, 12.0, Color::white(0.045));
                d2d.stroke_rounded_rect(br, 12.0, 1.0, Color::white(0.09));
            }
            d2d.draw_text(
                txt,
                br.inset(11.0, 7.0),
                &b_style.clone().color(Color::white(0.92)),
            );
        }

        if thinking {
            let ty = area.y + y_acc - 30.0 - state.scroll.offset;
            if !live_cmd.is_empty() {
                let pr = Rect::new(
                    area.x,
                    ty,
                    max_bubble_w.min(area.w - 16.0),
                    24.0,
                );
                d2d.fill_rounded_rect(pr, 8.0, Color::rgb(20, 20, 24));
                d2d.stroke_rounded_rect(pr, 8.0, 1.0, Color::white(0.09));
                let cmd_right_pad = if live_running { 36.0 } else { 86.0 };
                d2d.draw_text(
                    &format!("$ {}", live_cmd),
                    Rect::new(pr.x + 8.0, pr.y, pr.w - cmd_right_pad, pr.h),
                    &TextStyle::default()
                        .size(10.0)
                        .mono()
                        .color(Color::white(0.86))
                        .vcenter()
                        .ellipsis(),
                );
                if live_running {
                    d2d.draw_spinning_box(
                        pr.right() - 15.0,
                        pr.center_y(),
                        8.5,
                        input.now_ms,
                        Color::rgb(251, 191, 36),
                    );
                } else {
                    let (st_lbl, st_col) = if live_ok.unwrap_or(true) {
                        ("✓ Done", Color::rgb(52, 211, 153))
                    } else {
                        ("× Failed", Color::rgb(248, 113, 113))
                    };
                    d2d.draw_text(
                        st_lbl,
                        Rect::new(pr.right() - 78.0, pr.y, 70.0, pr.h),
                        &TextStyle::default()
                            .size(10.0)
                            .semibold()
                            .color(st_col)
                            .right()
                            .vcenter(),
                    );
                }
            } else {
                let tb = Rect::new(area.x, ty, 96.0, 24.0);
                d2d.fill_rounded_rect(tb, 8.0, Color::rgb(20, 20, 24));
                d2d.stroke_rounded_rect(tb, 8.0, 1.0, Color::white(0.09));
                d2d.draw_spinning_box(
                    tb.x + 14.0,
                    tb.center_y(),
                    8.5,
                    input.now_ms,
                    Color::rgb(251, 191, 36),
                );
                d2d.draw_text(
                    "Thinking",
                    Rect::new(tb.x + 26.0, tb.y, tb.w - 34.0, tb.h),
                    &TextStyle::default()
                        .size(10.5)
                        .color(Color::white(0.68))
                        .vcenter(),
                );
            }
        }
        d2d.pop_clip_rect();
        state.scroll.draw_v_bar(d2d, area, input);
    }

    // Bottom composer bar: 26x26 dark circle w/ 22px Companion + expandable capsule + Mic & Send buttons
    let comp_circle = Rect::new(bar.x, bar.bottom() - 29.0, 26.0, 26.0);
    d2d.fill_circle(
        comp_circle.center_x(),
        comp_circle.center_y(),
        13.0,
        Color::white(0.07),
    );
    comp_state.mood = if thinking {
        CompanionMood::Think
    } else if voice_live {
        CompanionMood::Speaking
    } else {
        CompanionMood::Idle
    };
    let comp_clicked = comp_renderer.draw(
        d2d,
        hits,
        "convo_mini_comp",
        comp_circle,
        22.0,
        &settings.avatar,
        settings.accent_hex(),
        custom_photo,
        comp_state,
        input,
    );
    CompanionRenderer::cycle_avatar_on_click(
        comp_clicked,
        settings,
        custom_photo,
        &svc.store,
        &svc.ui,
    );

    let inp_x = comp_circle.right() + 8.0;
    let inp_r = Rect::new(inp_x, bar.y, (bar.right() - inp_x).max(60.0), inp_h);
    if !state.attachments.is_empty() {
        let chip_strip = Rect::new(inp_r.x, inp_r.y - 30.0, inp_r.w, 22.0);
        draw_attachment_chips(
            d2d,
            hits,
            "convo_att",
            chip_strip,
            &mut state.attachments,
            input,
        );
    }

    let mut cap_style = TextInputStyle::capsule(inp_h);
    if inp_h > 38.0 {
        cap_style.radius = 13.0;
    }
    cap_style.pad_right = 62.0;
    let act = state.input.draw_styled(
        d2d,
        hits,
        "convo_inp",
        inp_r,
        "Message or /help...",
        false,
        Some(inp_txt_st),
        &cap_style,
        input,
    );
    if !act.pasted_attachments.is_empty() {
        append_unique_attachments(&mut state.attachments, act.pasted_attachments, 6);
    }

    let mic_r = Rect::new(inp_r.right() - 52.0, inp_r.bottom() - 27.0, 22.0, 22.0);
    let mh = hits.register(
        "convo_mic_btn",
        mic_r,
        CursorKind::Pointer,
        Some(format!("Live Voice AI ({})", settings.hotkey_voice)),
        input,
    );
    d2d.fill_circle(
        mic_r.center_x(),
        mic_r.center_y(),
        11.0,
        Color::white(if mh.hovered { 0.16 } else { 0.08 }),
    );
    d2d.draw_icon(
        IconId::Mic,
        Rect::new(mic_r.center_x() - 5.5, mic_r.center_y() - 5.5, 11.0, 11.0),
        Color::white(if mh.hovered { 0.96 } else { 0.72 }),
        2.0,
        1.0,
    );
    if mh.clicked {
        executor::start_voice_session(svc.clone(), PttMode::Command, true);
        return;
    }

    let can_send = !state.input.text.trim().is_empty() || !state.attachments.is_empty();
    let send_r = Rect::new(inp_r.right() - 27.0, inp_r.bottom() - 27.0, 22.0, 22.0);
    let stop_mode = thinking && !can_send;
    let sh = hits.register(
        if stop_mode {
            "convo_stop_btn"
        } else {
            "convo_send_btn"
        },
        send_r,
        CursorKind::Pointer,
        Some(
            if stop_mode {
                "Stop AI execution"
            } else {
                "Send message"
            }
            .to_string(),
        ),
        input,
    );
    if stop_mode {
        d2d.fill_circle(
            send_r.center_x(),
            send_r.center_y(),
            11.0,
            Color::rgba(248, 113, 113, if sh.hovered { 0.30 } else { 0.20 }),
        );
        d2d.fill_rounded_rect(
            Rect::new(send_r.center_x() - 4.0, send_r.center_y() - 4.0, 8.0, 8.0),
            2.0,
            Color::rgb(248, 113, 113),
        );
        if sh.clicked {
            svc.convo_ctrl.cancel_active(&svc.approval, &svc.pipe);
            svc.ui.send(UiEvent::ConvoThinking(false));
        }
    } else {
        d2d.fill_circle(
            send_r.center_x(),
            send_r.center_y(),
            11.0,
            if can_send {
                Color::white(if sh.hovered { 1.0 } else { 0.92 })
            } else {
                Color::white(if sh.hovered { 0.24 } else { 0.14 })
            },
        );
        d2d.draw_icon(
            IconId::ArrowUp,
            Rect::new(send_r.center_x() - 6.0, send_r.center_y() - 6.0, 12.0, 12.0),
            if can_send {
                Color::rgb(11, 11, 13)
            } else {
                Color::white(0.76)
            },
            2.1,
            1.0,
        );
    }

    let spawn_chat_run = |state: &mut ConvoTabState,
                          svc: &BackendServices,
                          target_sid: String,
                          prompt: String,
                          atts: Vec<PastedAttachment>| {
        state.next_run_id += 1;
        let rid = state.next_run_id;
        let cancel = svc.convo_ctrl.start_run(rid, &svc.approval, &svc.pipe);
        let svc_c = svc.clone();
        svc.ui.send(UiEvent::ConvoThinking(true));
        let cancel_c = cancel.clone();
        let jh = svc.rt.spawn(async move {
            let res = executor::handle_text_command_for_session(
                &svc_c,
                &prompt,
                &atts,
                true,
                RouterSurface::Conversation,
                Some(target_sid.clone()),
                Some(cancel_c.clone()),
            )
            .await;
            if !cancel_c.load(Ordering::Relaxed) {
                if !res.text.trim().is_empty() {
                    convo_remember_in_session(
                        &svc_c.store,
                        Some(&svc_c.ui),
                        Some(&target_sid),
                        "assistant",
                        &res.text,
                        &res.cmd,
                        res.cmd_ok,
                    );
                }
                svc_c.ui.send(UiEvent::ConvoThinking(false));
            }
            svc_c.convo_ctrl.finish_run(rid);
        });
        svc.convo_ctrl.attach_abort(rid, jh.abort_handle());
    };

    if resume_clicked {
        state.sessions_open = false;
        state.scroll_pending_bottom = true;
        let target_sid = if active_session_id.trim().is_empty() {
            resolve_store_active_id(&svc.store)
        } else {
            active_session_id.to_string()
        };
        convo_remember_in_session(
            &svc.store,
            Some(&svc.ui),
            Some(&target_sid),
            "user",
            "lanjutin",
            "",
            None,
        );
        spawn_chat_run(state, svc, target_sid, "lanjutin".to_string(), Vec::new());
    } else if !stop_mode && (act.submitted || sh.clicked) && can_send {
        let raw_msg = state.input.text.trim().to_string();
        let atts = std::mem::take(&mut state.attachments);
        state.input.clear();
        state.sessions_open = false;
        state.scroll_pending_bottom = true;
        let target_sid = if active_session_id.trim().is_empty() {
            resolve_store_active_id(&svc.store)
        } else {
            active_session_id.to_string()
        };
        if !atts.is_empty() {
            let prompt = if raw_msg.is_empty() {
                "Analisis lampiran ini.".to_string()
            } else {
                raw_msg.clone()
            };
            let sum = executor::format_attachment_summary(&atts);
            let user_log = if raw_msg.is_empty() {
                sum
            } else {
                format!("{} {}", sum, raw_msg)
            };
            convo_remember_in_session(
                &svc.store,
                Some(&svc.ui),
                Some(&target_sid),
                "user",
                &user_log,
                "",
                None,
            );
            spawn_chat_run(state, svc, target_sid, prompt, atts);
        } else {
            match harness::parse(&raw_msg) {
                ParsedInput::Command { name, args } => {
                    if name == "new" || name == "baru" {
                        let title = args.trim();
                        let _ = session_create(
                            &svc.store,
                            Some(&svc.ui),
                            if title.is_empty() { None } else { Some(title) },
                        );
                    } else {
                        convo_remember_in_session(
                            &svc.store,
                            Some(&svc.ui),
                            Some(&target_sid),
                            "user",
                            &raw_msg,
                            "",
                            None,
                        );
                        let svc_c = svc.clone();
                        svc.rt.spawn(async move {
                            let out = harness::run_command(&svc_c, &name, &args).await;
                            if !out.trim().is_empty() {
                                convo_remember_in_session(
                                    &svc_c.store,
                                    Some(&svc_c.ui),
                                    Some(&target_sid),
                                    "assistant",
                                    &out,
                                    "",
                                    None,
                                );
                            }
                        });
                    }
                }
                ParsedInput::Chat { text } => {
                    convo_remember_in_session(
                        &svc.store,
                        Some(&svc.ui),
                        Some(&target_sid),
                        "user",
                        &text,
                        "",
                        None,
                    );
                    spawn_chat_run(state, svc, target_sid, text, Vec::new());
                }
            }
        }
    }

    // Floating Session Selector Dropdown (drawn last above scroll area & composer)
    if state.sessions_open {
        let drop_h = (sessions.len() as f32 * 30.0 + 10.0).clamp(40.0, 176.0);
        let drop_r = Rect::new(notch_rect.x + 16.0, notch_rect.y + 66.0, 272.0, drop_h);
        if input.left_pressed
            && !drop_r.contains(input.mouse_x, input.mouse_y)
            && !sess_btn_r.contains(input.mouse_x, input.mouse_y)
        {
            state.sessions_open = false;
            return;
        }
        d2d.fill_rounded_rect(drop_r, 12.0, Color::rgb(18, 18, 22));
        d2d.stroke_rounded_rect(drop_r, 12.0, 1.0, Color::white(0.16));

        let inner_drop = drop_r.inset(6.0, 5.0);
        let content_h = (sessions.len() as f32) * 30.0;
        state
            .sessions_scroll
            .update_bounds(inner_drop.h, content_h, input);
        state.sessions_scroll.handle_wheel(inner_drop, false, input);

        d2d.push_clip_rect(inner_drop);
        for (i, s) in sessions.iter().enumerate() {
            let ry = inner_drop.y + i as f32 * 30.0 - state.sessions_scroll.offset;
            let row_r = Rect::new(inner_drop.x, ry, inner_drop.w, 27.0);
            if row_r.bottom() < inner_drop.y || row_r.y > inner_drop.bottom() {
                continue;
            }
            let is_active = s.id == active_session_id;
            let del_r = Rect::new(row_r.right() - 24.0, row_r.y + 3.5, 20.0, 20.0);
            let dh = hits.register(
                &format!("convo_sess_del_{}", i),
                del_r,
                CursorKind::Pointer,
                Some("Delete this session".to_string()),
                input,
            );
            let pick_r = Rect::new(row_r.x, row_r.y, (row_r.w - 26.0).max(40.0), row_r.h);
            let rh = hits.register(
                &format!("convo_sess_row_{}", i),
                pick_r,
                CursorKind::Pointer,
                Some(s.title.clone()),
                input,
            );

            if is_active || rh.hovered {
                d2d.fill_rounded_rect(
                    row_r,
                    8.0,
                    Color::white(if is_active { 0.13 } else { 0.07 }),
                );
            }
            if is_active {
                d2d.fill_circle(row_r.x + 10.0, row_r.center_y(), 3.0, Color::rgb(52, 211, 153));
            } else if s.interrupted.is_some() {
                d2d.fill_circle(row_r.x + 10.0, row_r.center_y(), 3.0, Color::rgb(251, 191, 36));
            }

            let meta_w = if !s.entries.is_empty() { 32.0 } else { 0.0 };
            d2d.draw_text(
                &s.title,
                Rect::new(row_r.x + 19.0, row_r.y, (pick_r.w - 22.0 - meta_w).max(40.0), row_r.h),
                &TextStyle::default()
                    .size(11.0)
                    .color(Color::white(if is_active { 0.96 } else { 0.80 }))
                    .vcenter()
                    .ellipsis(),
            );
            if !s.entries.is_empty() {
                d2d.draw_text(
                    &format!("({})", s.entries.len()),
                    Rect::new(pick_r.right() - 30.0, row_r.y, 28.0, row_r.h),
                    &TextStyle::default()
                        .size(9.5)
                        .color(Color::white(0.42))
                        .right()
                        .vcenter(),
                );
            }

            d2d.fill_circle(
                del_r.center_x(),
                del_r.center_y(),
                8.5,
                Color::white(if dh.hovered { 0.14 } else { 0.0 }),
            );
            d2d.draw_text(
                "×",
                del_r,
                &TextStyle::default()
                    .size(12.5)
                    .color(if dh.hovered {
                        Color::rgb(248, 113, 113)
                    } else {
                        Color::white(0.45)
                    })
                    .center()
                    .vcenter(),
            );

            if dh.clicked {
                let _ = session_delete(&svc.store, Some(&svc.ui), &s.id);
                state.scroll_pending_bottom = true;
                break;
            }
            if rh.clicked {
                let _ = session_switch(&svc.store, Some(&svc.ui), &s.id);
                state.sessions_open = false;
                state.scroll_pending_bottom = true;
                break;
            }
        }
        d2d.pop_clip_rect();
        state.sessions_scroll.draw_v_bar(d2d, inner_drop, input);
    }
}
