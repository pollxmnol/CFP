// CFP 2 — native chess app. No browser, no HTTP: Rust + a native window.
#![cfg_attr(all(windows, not(debug_assertions), not(feature = "shot")), windows_subsystem = "windows")]

slint::include_modules!();

mod anims;
mod app;
mod explain;
mod extras;
mod lichess;
mod strength;
mod maia;
mod arena;
mod fairy;
mod social;
mod tilt;
mod keys;
mod store;
mod profile;
mod play;
mod more;
mod archive;
mod clock;
mod dl;
mod motion;
mod chesscom;
mod common;
mod data;
mod engine;
mod game;
mod i18n;
mod packs;
mod perf;
mod platform;
mod review;
#[cfg(feature = "shot")]
mod shot;
mod tabs;

pub use common::*;

use std::collections::HashSet;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;

use slint::{ComponentHandle, Image, ModelRc, VecModel};

use app::*;
use engine::engine;
use game::*;
use i18n::Lang;

pub fn create_app(ui: &MainWindow, root: &str) {
    let st = load_settings();
    platform::SOUND_ON.store(st.sound, Ordering::Relaxed);
    let bots = load_bots(root);
    let bot_images: Vec<Image> = bots.iter().map(|b| Image::load_from_path(&b.path).unwrap_or_default()).collect();
    ui.set_bots(bots_model(&bots, &bot_images));
    ui.set_sel_bot(if bots.is_empty() { -1 } else { (bots.len() / 3) as i32 });
    ui.set_t_cc(st.cc_user.clone().into());
    ui.set_t_live(st.cc_user.clone().into());
    ui.set_t_syz(st.syzygy.clone().into());

    let icon_imgs: Vec<Image> = review::Grade::ORDER
        .iter()
        .map(|g| Image::load_from_path(std::path::Path::new(&format!("{}/Icons/{}.svg", root, g.key()))).unwrap_or_default())
        .collect();

    let found = engine::find_engines();
    let engine_present = !found.is_empty();
    let sys = perf::Sys { cpus: engine::num_cpus(), ram_mb: total_ram_mb(), max_hash: max_hash_mb() };

    let mut a = App {
        ui: ui.as_weak(),
        root: root.to_string(),
        game: Game::new(),
        mode: Mode::Free,
        flipped: false,
        selected: None,
        drag_from: None,
        promo: None,
        bots,
        bot_images,
        piece_imgs: vec![],
        icon_imgs,
        lang: Lang::from_code(&st.lang),
        st,
        sys,
        lines: vec![],
        lines_fen: String::new(),
        cancel: Arc::new(AtomicBool::new(false)),
        gen: 0,
        thinking: false,
        toast_timer: slint::Timer::default(),
        openings: std::collections::HashMap::new(),
        book: Book::build(),
        engine_present,
        engine_name: String::new(),
        engine_failed: false,
        tab: 0,
        pk_pieces: packs::list(root, "Pieces"),
        pk_sounds: packs::list(root, "Sounds"),
        pk_boards: packs::list(root, "Boards"),
        grades: vec![],
        grades_sig: String::new(),
        review_busy: false,
        review_cancel: Arc::new(AtomicBool::new(false)),
        review_kind: 0,
        has_report: false,
        rep_open: HashSet::new(),
        open_side: 0,
        trap_side: 0,
        open_items: vec![],
        trap_items: vec![],
        exp_moves: vec![],
        arch_players: vec![],
        arch_player_i: 0,
        arch_items: vec![],
        cc: ChessCom {
            user: String::new(), class_i: 0, result_i: 0, games: vec![], offset: 0, has_more: false, status: String::new(),
            card: String::new(), watching: false, speed_i: 1, timer: slint::Timer::default(), busy: false,
        },
        live: Live { watching: false, auto: true, stop: Arc::new(AtomicBool::new(false)), seen: HashSet::new(), first: true, games: vec![], card: String::new() },
        cc_current: None,
        ed: Editor { grid: Game::new().board(), tool: -1, white: true, castle: [true; 4], msg: String::new() },
        device_text: String::new(),
        game_id: 0,
        live_grades: std::collections::HashMap::new(),
        keys: vec![],
        keys_sig: String::new(),
        last_bar: (0.5, "—".to_string()),
        rep_filter: None,
        rep_side: 0,
        drill: None,
        net: None,
        net_gen: 0,
        net_status: String::new(),
        social: Default::default(),
        vision: None,
        guess: None,
        rush: None,
        blind: false,
        rush_review: false,
        over: None,
        lean: None,
        set_query: String::new(),
        endgame: 0,
        update_tag: String::new(),
        pgn_games: vec![],
        pgn_filter: String::new(),
        coach: Default::default(),
        progress: Default::default(),
        li_clock: None,
        drill_missed: false,
        li_list: vec![],
        trainer: None,
        stats: String::new(),
        explain_on: false,
        marks: vec![],
        mark_from: None,
        pre_from: None,
        premove: None,
        hint: None,
        anims: anims::list(root),
        anim_active: None,
        anim_timer: slint::Timer::default(),
        suppress_anim: false,
        clock: None,
        auto_flip: false,
        dl_text: String::new(),
        dl_busy: false,
        end_phase: 2,
        fx_timer: slint::Timer::default(),
    };
    ui.set_time_labels(ModelRc::new(VecModel::from(clock::TIMES.iter().map(|t| slint::SharedString::from(t.0)).collect::<Vec<_>>())));
    a.apply_lang();
    a.apply_pieces();
    a.apply_sounds();
    a.apply_board();
    a.openings = build_openings();
    a.load_archive();
    a.refresh();

    // the engine: the one chosen last time, else the first one found
    if engine_present {
        let want = a.st.engine_path.clone();
        if !want.is_empty() && std::path::Path::new(&want).exists() {
            std::thread::spawn(move || {
                let _ = engine().load(&want);
            });
        } else {
            engine().preload();
        }
        std::thread::spawn(|| {
            std::thread::sleep(Duration::from_millis(400));
            for _ in 0..40 {
                let st = engine().status();
                if st.alive {
                    let name = st.name.clone();
                    let _ = slint::invoke_from_event_loop(move || {
                        with_app(|a| {
                            a.engine_name = name;
                            a.refresh();
                        });
                    });
                    break;
                }
                std::thread::sleep(Duration::from_millis(500));
            }
        });
    }
    APP.with(|c| *c.borrow_mut() = Some(a));
    with_app(|a| a.restart_search());

    macro_rules! cb {
        ($setter:ident, |$a:ident $(, $p:ident)*| $body:expr) => {
            ui.$setter(move |$($p),*| {
                with_app(|$a| $body);
            });
        };
    }
    cb!(on_board_down, |a, v| a.board_down(v as usize));
    cb!(on_board_up, |a, v| a.board_up(v as usize));
    cb!(on_start_game, |a, b, s, t, f| a.start_game(b, s, t, f));
    cb!(on_step_volume, |a, d| {
        a.st.volume = (a.st.volume + d * 10).clamp(0, 100);
        a.apply_sounds();
        platform::play("move");
        a.save_settings();
        a.refresh();
    });
    cb!(on_toggle_mate_fx, |a| {
        a.st.mate_fx = if a.st.mate_fx == "classic" { "video".into() } else { "classic".into() };
        a.save_settings();
        a.refresh();
    });
    cb!(on_dl_engine, |a| a.download_engine());
    with_app(|a| {
        a.show_welcome();
        a.auto_backup();
        a.apply_board();
    });
    play::check_update();
    ui.on_action_of(|t| {
        let mut id = -1;
        with_app(|a| id = a.action_of(&t));
        id
    });
    let ticker = slint::Timer::default();
    ticker.start(slint::TimerMode::Repeated, Duration::from_millis(100), || {
        with_app(|a| a.clock_tick());
    });
    std::mem::forget(ticker);
    cb!(on_flip, |a| {
        a.flipped = !a.flipped;
        a.refresh();
    });
    cb!(on_undo, |a| a.undo());
    cb!(on_resign, |a| a.resign());
    cb!(on_claim_draw, |a| a.claim_draw());
    cb!(on_toggle_analysis, |a| {
        a.st.analysis = !a.st.analysis;
        a.lines.clear();
        a.restart_search();
        a.refresh();
        a.save_settings();
    });
    cb!(on_goto_ply, |a, i| a.goto(i.max(0) as usize));
    cb!(on_nav, |a, k| a.nav(k));
    cb!(on_copy_fen, |a| a.copy_fen());
    cb!(on_paste, |a| a.paste());
    cb!(on_load_pgn, |a| a.load_pgn());
    cb!(on_save_pgn, |a| a.save_pgn());
    cb!(on_cycle_lang, |a| {
        a.lang = a.lang.next();
        a.st.lang = a.lang.code().to_string();
        a.apply_lang();
        a.refresh();
        a.save_settings();
    });
    cb!(on_toggle_sound, |a| {
        let v = !platform::SOUND_ON.load(Ordering::Relaxed);
        platform::SOUND_ON.store(v, Ordering::Relaxed);
        a.st.sound = v;
        a.refresh();
        a.save_settings();
    });
    cb!(on_toggle_arrows, |a| {
        a.st.arrows = !a.st.arrows;
        a.refresh();
        a.save_settings();
    });
    cb!(on_toggle_icons, |a| {
        a.st.icons = !a.st.icons;
        a.refresh();
        a.save_settings();
    });
    cb!(on_promo_pick, |a, r| a.promo_pick(r));
    cb!(on_set_tab, |a, t| {
        if t == 3 {
            a.load_archive();
        }
        a.set_tab(t);
    });
    cb!(on_set_mode, |a, i| a.set_mode(i));
    cb!(on_run_review, |a, k| {
        a.st.cc_kind = k;
        a.start_review(k as u8);
    });
    cb!(on_stop_review, |a| a.review_cancel.store(true, Ordering::Relaxed));
    cb!(on_graph_click, |a, f| a.graph_click(f));
    cb!(on_rep_click, |a, i| a.rep_click(i));
    cb!(on_grade_click, |a, i, side| a.grade_click(i, side));
    cb!(on_arch_click, |a, i| a.arch_open(i.max(0) as usize));
    cb!(on_arch_open, |a, i| a.arch_open(i.max(0) as usize));
    cb!(on_arch_delete, |a, i| a.arch_delete(i.max(0) as usize));
    cb!(on_arch_player_next, |a| a.arch_player_next());
    cb!(on_cc_search, |a| a.cc_search(false));
    cb!(on_cc_more_clicked, |a| a.cc_search(true));
    cb!(on_cc_class_next, |a| {
        a.cc.class_i = (a.cc.class_i + 1) % 5;
        if !a.cc.user.is_empty() {
            a.cc_search(false);
        } else {
            a.refresh();
        }
    });
    cb!(on_cc_result_next, |a| {
        a.cc.result_i = (a.cc.result_i + 1) % 4;
        if !a.cc.user.is_empty() {
            a.cc_search(false);
        } else {
            a.refresh();
        }
    });
    cb!(on_cc_watch, |a, i| a.cc_watch(i.max(0) as usize));
    cb!(on_cc_review, |a, i| a.cc_review(i.max(0) as usize));
    cb!(on_cc_stop_watch, |a| {
        a.cc_stop_watch();
        a.refresh();
    });
    cb!(on_cc_speed_next, |a| a.cc_speed_next());
    cb!(on_live_toggle, |a| a.live_toggle());
    cb!(on_live_auto_toggle, |a| {
        a.live.auto = !a.live.auto;
        a.refresh();
    });
    cb!(on_live_watch, |a, i| a.live_open(i, false));
    cb!(on_live_review, |a, i| a.live_open(i, true));
    cb!(on_open_search, |a, _t| a.refresh());
    cb!(on_open_side_next, |a| {
        a.open_side = (a.open_side + 1) % 3;
        a.refresh();
    });
    cb!(on_open_click, |a, i| a.open_click(i.max(0) as usize));
    cb!(on_exp_click, |a, i| a.exp_click(i.max(0) as usize));
    cb!(on_trap_search, |a, _t| a.refresh());
    cb!(on_trap_side_next, |a| {
        a.trap_side = (a.trap_side + 1) % 3;
        a.refresh();
    });
    cb!(on_trap_click, |a, i| a.trap_click(i.max(0) as usize));
    cb!(on_board_drop_out, |a| a.board_drop_out());
    cb!(on_ed_drop, |a, v, p| a.ed_drop(v.max(0) as usize, p));
    cb!(on_right_down, |a, v| a.right_down(v.max(0) as usize));
    cb!(on_right_up, |a, v| a.right_up(v.max(0) as usize));
    cb!(on_ask_hint, |a| a.ask_hint());
    cb!(on_li_fetch, |a, n| a.li_games(n.to_string()));
    cb!(on_li_open, |a, i| a.li_open(i.max(0) as usize));
    cb!(on_li_play, |a, t, k| a.li_play(t.to_string(), k));
    cb!(on_engine_set, |a, d, s| a.engine_set(d, s));
    cb!(on_backup, |a| a.backup());
    cb!(on_restore, |a| a.restore());
    cb!(on_welcome_close, |a| a.welcome_close());
    cb!(on_li_draw, |a| a.net_send("draw"));
    cb!(on_puzzle_next, |a| a.puzzle_next());
    {
        ui.on_rush_retry(|i| {
            with_app(|a| a.rush_retry(i as usize));
        });
    }
    cb!(on_endgame_next, |a| a.endgame_next());
    cb!(on_tour_play, |a| a.tournament_play());
    cb!(on_pgn_open, |a| a.pgn_open());
    cb!(on_pgn_search, |a, q| a.pgn_search(q.to_string()));
    cb!(on_pgn_pick, |a, i| a.pgn_pick(i.max(0) as usize));
    cb!(on_open_update, |a| a.open_update());
    cb!(on_resume_saved, |a| a.resume_saved());
    cb!(on_coord_start, |a| a.coord_start());
    cb!(on_key_hint, |a| a.ask_hint());
    cb!(on_store_get, |a, i| a.store_get(i.max(0) as usize));
    cb!(on_store_source, |a, i| a.store_source(i.max(0) as usize));
    cb!(on_set_search, |a, q| a.set_search(q.to_string()));
    cb!(on_store_delete, |a, i| a.store_delete(i.max(0) as usize));
    cb!(on_assign_key, |a, i, t| a.assign_key(i, &t));
    cb!(on_reset_keys, |a| a.reset_keys());
    cb!(on_drag_tick, |a, p, x, c| a.drag_tick(p, x, c));
    cb!(on_drag_end, |a| a.drag_end());
    cb!(on_variant_start, |a, v| a.variant_start(v.clamp(1, 3) as u8));
    cb!(on_campaign_play, |a| a.campaign_play());
    cb!(on_rush_toggle, |a| a.rush_toggle());
    cb!(on_blind_toggle, |a| a.blind_toggle());
    cb!(on_rush_show, |a| a.rush_show(true));
    cb!(on_rush_hide, |a| a.rush_show(false));
    cb!(on_over_action, |a, i| a.over_action(i));
    cb!(on_vision_next, |a| a.vision_next());
    cb!(on_guess_start, |a| a.guess_start());
    cb!(on_rep_add, |a| a.rep_add());
    cb!(on_rep_review, |a| a.rep_review());
    cb!(on_set_player, |a, n| a.set_player(n.to_string()));
    cb!(on_chat_send, |a, t| a.chat_send(t.to_string()));
    cb!(on_lan_action, |a, i| a.lan_action(i));
    cb!(on_pref, |a, i| a.pref(i));
    cb!(on_toggle_coach, |a| a.toggle_coach());
    cb!(on_add_engine, |a| a.add_engine());
    cb!(on_export_png, |a| a.export_png());
    cb!(on_export_gif, |a| a.export_gif());
    cb!(on_net_host, |a| a.net_host());
    cb!(on_net_join, |a, h| a.net_join(h.to_string()));
    cb!(on_net_stop, |a| a.net_stop());
    cb!(on_toggle_train, |a| a.toggle_train());
    cb!(on_daily_trap, |a| a.daily_trap());
    cb!(on_toggle_explain, |a| {
        a.explain_on = !a.explain_on;
        a.refresh();
    });
    cb!(on_drill_next, |a| a.drill_next());
    cb!(on_drill_stop, |a| a.drill_stop());
    cb!(on_toggle_stats, |a| a.toggle_stats());
    cb!(on_play_here, |a, b| a.play_here(b));
    cb!(on_ed_pick, |a, t| {
        a.ed.tool = t;
        a.refresh();
    });
    cb!(on_ed_turn, |a, w| {
        a.ed.white = w;
        a.refresh();
    });
    cb!(on_ed_castle, |a, i| {
        let i = i.clamp(0, 3) as usize;
        a.ed.castle[i] = !a.ed.castle[i];
        a.refresh();
    });
    cb!(on_ed_apply, |a| a.ed_apply());
    cb!(on_ed_clear, |a| {
        a.ed.grid = [-1; 64];
        a.refresh();
    });
    cb!(on_ed_start, |a| {
        a.ed.grid = Game::new().board();
        a.ed.white = true;
        a.ed.castle = [true; 4];
        a.refresh();
    });
    cb!(on_ed_from_board, |a| {
        a.ed_from_board();
        a.refresh();
    });
    cb!(on_step_depth, |a, d| a.step_depth(d));
    cb!(on_step_lines, |a, d| a.step_lines(d));
    cb!(on_step_threads, |a, d| a.step_threads(d));
    cb!(on_step_hash, |a, d| a.step_hash(d));
    cb!(on_pack_step, |a, k, d| a.pack_step(k, d));
    cb!(on_engine_pick, |a, i| a.engine_pick(i.max(0) as usize));
    cb!(on_syzygy_set, |a, t| {
        a.st.syzygy = t.trim().to_string();
        a.save_settings();
    });
    cb!(on_test_device, |a| a.test_device());
    cb!(on_key_nav, |a, k| a.nav(k));
    cb!(on_key_flip, |a| {
        a.flipped = !a.flipped;
        a.refresh();
    });
    cb!(on_key_undo, |a| a.undo());
    let _ = ModelRc::new(VecModel::from(Vec::<i32>::new()));
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let mut flag_root = String::new();
    let mut i = 1;
    while i < args.len() {
        if args[i] == "--root" && i + 1 < args.len() {
            flag_root = args[i + 1].clone();
            i += 1;
        }
        i += 1;
    }
    let root = find_root(&flag_root);
    if root.is_empty() {
        show_error("CFP", "The 'Pieces' folder was not found next to CFP.exe.\n\nKeep CFP.exe together with its folders (Pieces, Sounds, Boards, Bots, Icons, Data, engines).");
        return;
    }
    let _ = APP_ROOT.set(root.clone());
    set_log_path(format!("{}/cfp.log", user_dir()));
    logf(&format!("CFP 2 starting, root={}", root));

    #[cfg(feature = "shot")]
    {
        shot::run(&root, &args);
    }

    #[cfg(not(feature = "shot"))]
    {
        let ui = MainWindow::new().expect("window");
        create_app(&ui, &root);
        let _ = ui.run();
        engine().shutdown();
    }
}
