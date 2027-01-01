#![cfg_attr(
    all(windows, not(debug_assertions), not(feature = "capture")),
    windows_subsystem = "windows"
)]
mod coach;
mod corpus;
mod diagnostic;
mod dictionary;
mod extensions;
mod files;
mod find;
mod forms;
mod graph;
mod grid;
mod guide;
mod ingest;
mod models;
mod monitor;
mod overview;
mod preferences;
mod projects;
#[cfg(feature = "capture")]
mod replay;
mod research;
mod results;
mod shell;
mod speech;
mod widgets;

use coach::GuidedControl;
use forms::{Editor, Form, Intent, Item};
use gpui_liquid_glass::{
    Choice, Dialog, Glass, Mode, Motion, Notice, Palette, Picker, PickerStyle, Placement, Question,
    Settings, Surface, Switch, Tabs, appearance, button,
    components::{badge, bold, col, dot, gap, hairline, icon, row, tap, text, tint},
    gpui::{
        assets::IconName as Icon,
        component::{
            Root,
            input::{Input, InputState, Textarea, TextareaState},
            scroll::Scrollbar,
            tooltip::Tooltip,
        },
        prelude::*,
        *,
    },
    surfaces::{search_field, sidebar},
    tool,
};
use serde_json::{Value, json};
use shell::{Page, Studio};
use std::{ops::Range, path::PathBuf};
use textflow_core::{
    engine::{self, Action as Op, Config, Engine, Event, Reply},
    model::{self, Progress, Project, Workspace, field, rows, string, timestamp},
    table::{self, Selection, display},
    workflow::{self, Workflow},
};
use widgets::*;

fn main() {
    #[cfg(feature = "capture")]
    if replay::requested() {
        return;
    }
    let checking = diagnostic::requested();
    let prefs = preferences::load();
    textflow_core::prefer_threads(prefs.threads as usize);
    let settings = prefs.settings();
    gpui_liquid_glass::gpui::application()
        .with_assets(gpui_liquid_glass::gpui::assets::AllAssets)
        .run(move |cx| {
            gpui_liquid_glass::gpui::init(cx);
            cx.on_window_closed(|cx, _| {
                if cx.windows().is_empty() {
                    cx.quit()
                }
            })
            .detach();
            let mut dims = size(px(1296.), px(830.));
            if let Some(screen) = cx.primary_display() {
                let space = screen.bounds().size;
                dims.width = dims.width.min((space.width - px(44.)).max(px(720.)));
                dims.height = dims.height.min((space.height - px(108.)).max(px(500.)));
            }
            let pending = cx.open_window(
                WindowOptions {
                    show: !checking,
                    focus: !checking,
                    window_bounds: Some(WindowBounds::Windowed(Bounds::centered(None, dims, cx))),
                    window_min_size: Some(size(px(720.), px(500.))),
                    titlebar: Some(TitlebarOptions {
                        title: Some("TextFlow Studio".into()),
                        ..Default::default()
                    }),
                    ..Default::default()
                },
                move |w, cx| {
                    appearance::install(w, cx, settings);
                    let studio = cx.new(|cx| Studio::new(None, w, cx));
                    if checking {
                        diagnostic::exercise(studio.clone(), w, cx)
                    }
                    cx.new(|cx| Root::new(studio, w, cx).bg(rgba(0)))
                },
            );
            cx.spawn(async move |cx| {
                if let Err(e) = pending.await {
                    eprintln!("{e:#}");
                    cx.update(|cx| cx.quit());
                } else if !checking {
                    cx.update(|cx| cx.activate(true));
                }
            })
            .detach();
        });
}
