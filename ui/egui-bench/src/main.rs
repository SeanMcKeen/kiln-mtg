//! Same logical fixture sizes as the Svelte measurement prototype. No engine,
//! model, card dataset, service connection or production UI behavior.
use eframe::egui::{self, Color32, Pos2, Stroke, Vec2};
use serde::Serialize;
use std::{
    collections::{BTreeMap, VecDeque},
    time::{Instant, SystemTime, UNIX_EPOCH},
};
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Case {
    Games,
    Logs,
    Charts,
    Board,
}
impl Case {
    fn key(self) -> &'static str {
        match self {
            Self::Games => "games",
            Self::Logs => "logs",
            Self::Charts => "charts",
            Self::Board => "board",
        }
    }
    fn action(self) -> &'static str {
        match self {
            Self::Games | Self::Logs => "table-jump",
            Self::Charts => "chart-toggle",
            Self::Board => "board-jump",
        }
    }
    fn label(self) -> &'static str {
        match self {
            Self::Games => "Game table",
            Self::Logs => "Detailed logs",
            Self::Charts => "Report series",
            Self::Board => "Card table",
        }
    }
}
#[derive(Debug, Serialize)]
struct Sample {
    case: String,
    action: String,
    milliseconds: f64,
}
#[derive(Default)]
struct Lab {
    case: Option<Case>,
    selected: usize,
    samples: VecDeque<Sample>,
    pending: Option<(Instant, u8, Case, &'static str)>,
    chart_muted: bool,
    board_end: bool,
    board_jump: Option<bool>,
    hardware: String,
    os: String,
    accessibility: String,
    status: String,
    jump: Option<usize>,
}
impl Lab {
    fn capture(&mut self, ctx: &egui::Context, case: Case, action: &'static str, started: Instant) {
        self.pending = Some((started, 2, case, action));
        ctx.request_repaint();
    }
    fn p95(&self, case: Case) -> Option<f64> {
        let mut values: Vec<_> = self
            .samples
            .iter()
            .filter(|s| s.case == case.key() && s.action == case.action())
            .map(|s| s.milliseconds)
            .collect();
        if values.len() < 20 {
            return None;
        }
        values.sort_by(f64::total_cmp);
        Some(values[(values.len() * 95).div_ceil(100).saturating_sub(1)])
    }
    fn export(&mut self) {
        let mut groups: BTreeMap<(&str, &str), Vec<f64>> = BTreeMap::new();
        for sample in &self.samples {
            groups
                .entry((&sample.case, &sample.action))
                .or_default()
                .push(sample.milliseconds);
        }
        let summaries: Vec<_> = groups.into_iter().map(|((case, action), mut values)| {
            values.sort_by(f64::total_cmp);
            let p95 = (values.len() >= 20).then(|| values[(values.len()*95).div_ceil(100).saturating_sub(1)]);
            serde_json::json!({"case":case,"action":action,"sample_count":values.len(),"handler_to_frame_p95_ms":p95})
        }).collect();
        let report = serde_json::json!({"format":"kiln-ui-measurement/2","toolkit":"egui-0.37.0-prototype","recorded_at_unix":SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_secs().to_string(),
            "fixtures":{"logs":100000,"games":1000000,"series":24,"objects":1000},"samples":self.samples,"summaries":summaries,
            "notes":{"hardware":self.hardware,"os":self.os,"accessibility":self.accessibility,"build":if cfg!(debug_assertions) {"development"}else{"release"}},
            "frontend_rss_bytes":null,"native_startup_ms":null,"engine_throughput_overhead":null,"accessibility_passed":null,"gate":"incomplete",
            "method":"Handler start through two requested egui UI frames; not OS event latency or proof of GPU presentation.","limitations":["Superseded and >2-second observations are excluded; this is not an unbiased tail-latency benchmark.","Accessibility, RSS, startup and engine overhead remain unmeasured.","Compare actions separately; keyboard and scripted jumps are not pooled."]});
        let result = serde_json::to_vec_pretty(&report)
            .map_err(|e| e.to_string())
            .and_then(|bytes| {
                std::fs::write("kiln-egui-observations.json", bytes).map_err(|e| e.to_string())
            });
        self.status = match result {
            Ok(()) => "Wrote kiln-egui-observations.json in the working directory".into(),
            Err(error) => error,
        };
    }
    fn table(&mut self, ui: &mut egui::Ui, case: Case) {
        let count = if case == Case::Games {
            1_000_000
        } else {
            100_000
        };
        ui.label("Arrow keys select. Home/End jump. Rows are generated for the visible window.");
        let started = Instant::now();
        let next = if ui.ctx().text_edit_focused() {
            None
        } else {
            ui.input(|i| {
                if i.key_pressed(egui::Key::End) {
                    Some(count - 1)
                } else if i.key_pressed(egui::Key::Home) {
                    Some(0)
                } else if i.key_pressed(egui::Key::ArrowDown) {
                    Some((self.selected + 1).min(count - 1))
                } else if i.key_pressed(egui::Key::ArrowUp) {
                    Some(self.selected.saturating_sub(1))
                } else {
                    None
                }
            })
        };
        if let Some(next) = next {
            self.selected = next;
            self.jump = Some(next);
            self.capture(ui.ctx(), case, "table-keyboard", started);
        }
        let mut area = egui::ScrollArea::vertical()
            .id_salt(case.label())
            .max_height(480.0);
        if let Some(index) = self.jump.take() {
            area = area.vertical_scroll_offset(index as f32 * (36.0 + ui.spacing().item_spacing.y));
        }
        area.show_rows(ui,36.0,count,|ui,range| {
            for index in range {
                ui.horizontal(|ui| {
                    ui.set_min_height(36.0);
                    if case==Case::Games {
                        let seed=(index as u64+1).wrapping_mul(11_400_714_819_323_198_485);
                        let outcome=if index%31==0 {"Capped"} else if index%13==0 {"Draw"}else{"Win"};
                        let config=if index%5==0 {"Base".into()}else{format!("Variant {}",index%5)};
                        ui.monospace(format!("{index:>7}   {config:<12}   {outcome:<7}   Fixture deck {}    turns {:>2}    seed {seed}",index%4+1,12+index%29));
                    } else {
                        let kinds=["Priority passed","Land played","Spell cast","Ability activated","Stack resolved","Decision recorded"];
                        ui.monospace(format!("{index:>7}  turn {:>5}  {:<20}  Seat {} · synthetic choice {} · object #{}g0",index/48+1,kinds[index%6],index%4+1,index as u64*137,index%64));
                    }
                    if index==self.selected {ui.label("selected");}
                });
            }
        });
        ui.label(format!(
            "{count} logical rows · row {} selected",
            self.selected
        ));
    }
    fn charts(ui: &mut egui::Ui, muted: bool) {
        ui.label("24 synthetic series · 32 shared integer bins · counts only");
        let (response, painter) =
            ui.allocate_painter(Vec2::new(ui.available_width(), 320.0), egui::Sense::hover());
        let rect = response.rect;
        let colors = [
            Color32::from_rgb(112, 164, 244),
            Color32::from_rgb(199, 154, 245),
            Color32::from_rgb(100, 200, 170),
            Color32::from_rgb(226, 174, 103),
            Color32::from_rgb(238, 135, 155),
            Color32::from_rgb(143, 184, 204),
        ];
        for n in [0, 20, 40, 60, 80] {
            let y = rect.bottom() - 25.0 - n as f32 * 3.0;
            painter.line_segment(
                [
                    Pos2::new(rect.left() + 40.0, y),
                    Pos2::new(rect.right() - 20.0, y),
                ],
                Stroke::new(1.0, Color32::from_gray(60)),
            );
        }
        for series in 0..24 {
            if series == 0 && muted {
                continue;
            }
            let points = (0..32)
                .map(|bin| {
                    let x = bin as f64;
                    let y = (70.0
                        * (-(x - 9.0 - (series % 8) as f64).powi(2)
                            / (18.0 + (series % 5) as f64))
                            .exp()
                        + ((bin * (series + 3)) % 11) as f64)
                        .round()
                        .max(0.0);
                    Pos2::new(
                        rect.left() + 40.0 + bin as f32 * (rect.width() - 60.0) / 31.0,
                        rect.bottom() - 25.0 - y as f32 * 3.0,
                    )
                })
                .collect();
            painter.add(egui::Shape::line(
                points,
                Stroke::new(1.5, colors[series % 6]),
            ));
        }
    }
    fn board(ui: &mut egui::Ui, jump: Option<bool>) {
        ui.label("1,000 synthetic objects · no card images or game connection");
        let columns = (ui.available_width() / 150.0).floor().max(2.0) as usize;
        let mut area = egui::ScrollArea::vertical()
            .id_salt("board")
            .max_height(480.0);
        if let Some(end) = jump {
            let offset = if end {
                1000_usize.div_ceil(columns) as f32 * (180.0 + ui.spacing().item_spacing.y)
            } else {
                0.0
            };
            area = area.vertical_scroll_offset(offset);
        }
        area.show_rows(ui, 180.0, 1000_usize.div_ceil(columns), |ui, rows| {
            for row in rows {
                ui.horizontal(|ui| {
                    ui.set_min_height(180.0);
                    for index in row * columns..((row + 1) * columns).min(1000) {
                        ui.allocate_ui(Vec2::new(140.0, 170.0), |ui| {
                            egui::Frame::group(ui.style()).show(ui, |ui| {
                                ui.label(format!("Seat {}", index % 4 + 1));
                                ui.strong(format!("Fixture object {}", index + 1));
                                ui.add_space(25.0);
                                ui.label(if index % 3 == 0 {
                                    "Token creature"
                                } else {
                                    "Creature"
                                });
                                ui.label(if index % 7 == 0 { "Tapped" } else { "Untapped" });
                                ui.monospace(format!("{}/{}", index % 9 + 1, index % 7 + 1));
                            });
                        });
                    }
                });
            }
        });
    }
}
impl eframe::App for Lab {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let case = self.case.unwrap_or(Case::Games);
        if let Some((started, left, measured_case, action)) = self.pending.take() {
            // A case switch supersedes the old observation. Keep its identity
            // with the pending action rather than reading today's selected tab.
            if measured_case == case && started.elapsed().as_secs_f64() <= 2.0 {
                if left > 1 {
                    self.pending = Some((started, left - 1, measured_case, action));
                    ui.ctx().request_repaint();
                } else {
                    if self.samples.len() >= 4096 {
                        self.samples.pop_front();
                    }
                    self.samples.push_back(Sample {
                        case: measured_case.key().into(),
                        action: action.into(),
                        milliseconds: started.elapsed().as_secs_f64() * 1000.0,
                    });
                }
            }
        }
        ui.heading("Kiln · interface lab / egui comparison");
        ui.label("SYNTHETIC FIXTURES · gate pending · no workspace/model/API connection");
        ui.separator();
        ui.horizontal(|ui| {
            for candidate in [Case::Games, Case::Logs, Case::Charts, Case::Board] {
                if ui
                    .selectable_label(case == candidate, candidate.label())
                    .clicked()
                {
                    self.case = Some(candidate);
                    self.selected = 0;
                    self.jump = None;
                    self.board_jump = None;
                    self.pending = None;
                    ui.ctx().request_repaint();
                }
            }
        });
        let case = self.case.unwrap_or(Case::Games);
        ui.horizontal(|ui| {
            ui.label(
                self.p95(case)
                    .map_or("p95: at least 20 samples required".into(), |n| {
                        format!("Handler → frame p95: {n:.1} ms")
                    }),
            );
            if ui.button("Capture transition").clicked() {
                let started = Instant::now();
                match case {
                    Case::Games | Case::Logs => {
                        self.selected = if self.selected == 0 {
                            if case == Case::Games { 999999 } else { 99999 }
                        } else {
                            0
                        };
                        self.jump = Some(self.selected);
                    }
                    Case::Charts => self.chart_muted = !self.chart_muted,
                    Case::Board => {
                        self.board_end = !self.board_end;
                        self.board_jump = Some(self.board_end);
                    }
                }
                self.capture(ui.ctx(), case, case.action(), started);
            }
            if ui.button("Export observations").clicked() {
                self.export();
            }
        });
        ui.separator();
        match case {
            Case::Games | Case::Logs => self.table(ui, case),
            Case::Charts => Self::charts(ui, self.chart_muted),
            Case::Board => Self::board(ui, self.board_jump.take()),
        }
        ui.separator();
        ui.collapsing("Observation metadata", |ui| {
            ui.label("Hardware");
            ui.text_edit_singleline(&mut self.hardware);
            ui.label("OS / graphics / screen reader");
            ui.text_edit_singleline(&mut self.os);
            ui.label("Accessibility observations (not an automatic pass)");
            ui.text_edit_multiline(&mut self.accessibility);
        });
        ui.label(&self.status);
    }
}
fn main() -> eframe::Result {
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_inner_size([1440.0, 900.0])
            .with_min_inner_size([800.0, 600.0]),
        ..Default::default()
    };
    eframe::run_native(
        "Kiln · egui interface lab",
        options,
        Box::new(|_| Ok(Box::new(Lab::default()))),
    )
}
