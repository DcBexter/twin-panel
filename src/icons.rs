//! The small pictures of the program: own drawings from simple shapes on a 16x16 grid, and which command shows which.
use super::{
    cmds, egui, more, rgb, vec2, Align2, Cmd, Color32, FontId, Pos2, Rect, Shape, Stroke, StrokeKind, SIDE, TOOLS,
};

/// How many pictures `icon_at` draws.
pub const PICS: u8 = 81;

/// The pictures of the commands besides those of the standard bars.
const OF: &[(u8, &str)] = &[
    (32, "cm_Delete"),
    (33, "cm_OpenRecycled"),
    (34, "cm_DirectoryHotlist"),
    (35, "cm_DirectoryHistory"),
    (37, "cm_GoToParent"),
    (38, "cm_GoToRoot"),
    (39, "cm_ExecuteDOS"),
    (39, "cm_FocusCmdLine"),
    (40, "cm_Config"),
    (41, "cm_Properties"),
    (41, "cm_VersionInfo"),
    (42, "cm_CompareFilesByContent"),
    (42, "cm_CompareDirs"),
    (43, "cm_Exchange"),
    (44, "cm_MatchSrc"),
    (45, "cm_OpenNewTab"),
    (46, "cm_CloseCurrentTab"),
    (47, "cm_SrcUserSpec"),
    (47, "cm_QuickFilter"),
    (48, "cm_SpreadSelection"),
    (48, "cm_SelectAll"),
    (49, "cm_ShrinkSelection"),
    (49, "cm_ClearAll"),
    (50, "cm_SwitchHidSys"),
    (50, "cm_SwitchHid"),
    (51, "cm_PrintFile"),
    (51, "cm_PrintDir"),
    (52, "cm_SetAttrib"),
    (52, "cm_ToggleLockCurrentTab"),
    (53, "cm_CRCcreate"),
    (54, "cm_Split"),
    (55, "cm_Combine"),
    (56, "cm_NetConnect"),
    (57, "cm_NetDisconnect"),
    (57, "cm_FtpDisconnect"),
    (58, "cm_VolumeId"),
    (59, "cm_EditComment"),
    (59, "cm_SrcComments"),
    (60, "cm_CreateShortcut"),
    (60, "cm_Associate"),
    (60, "cm_InternalAssociate"),
    (61, "cm_OpenDesktop"),
    (61, "cm_SysInfo"),
    (62, "cm_SrcByName"),
    (62, "cm_SrcBySize"),
    (62, "cm_SrcByExt"),
    (62, "cm_SrcByDateTime"),
    (63, "cm_SwitchDarkMode"),
    (64, "cm_HelpIndex"),
    (65, "cm_CheckForUpdates"),
    (66, "cm_CutToClipboard"),
    (67, "cm_PasteFromClipboard"),
    (68, "cm_OpenAsUser"),
    (69, "cm_SrcCustomViewMenu"),
    (69, "cm_CustomColumnDlg"),
    (69, "cm_CustomColumnConfig"),
    (70, "cm_SrcQuickView"),
    (71, "cm_OpenTransferManager"),
    (72, "cm_Keyboard"),
    (73, "cm_Exit"),
    (74, "cm_NetShareDir"),
    (75, "cm_ConfigSaveSettings"),
    (75, "cm_ConfigSavePos"),
    (76, "cm_ButtonConfig"),
    (76, "cm_OwnCommands"),
    (76, "cm_ChangeStartMenu"),
    (77, "cm_ZoomIn"),
    (78, "cm_ZoomOut"),
    (79, "cm_CRCcheck"),
    (79, "cm_TestArchive"),
    (4, "cm_CDtree"),
    (20, "cm_CopyToClipboard"),
    (17, "cm_EditNewFile"),
    (24, "cm_Encode"),
    (24, "cm_Decode"),
    (80, "cm_OpenDrives"),
    (31, "cm_GetFileSpace"),
];

/// The picture that belongs to a command.
pub fn pic_of(cmd: Cmd) -> Option<u8> {
    let own = || OF.iter().find(|(_, name)| cmds::cmd_of(name) == Some(cmd)).map(|(n, _)| *n);
    TOOLS.iter().chain(SIDE).find(|t| t.1 == Some(cmd)).map(|t| t.0).or_else(own)
}

/// Small pictures drawn from simple shapes on a 16x16 grid (own drawings).
pub fn icon(p: &egui::Painter, r: Rect, ic: u8) {
    icon_at(p, r, ic, 1.0);
}

const YEL: Color32 = rgb(255, 206, 70);
const YEL2: Color32 = rgb(226, 166, 30);
const GRN: Color32 = rgb(56, 160, 60);
const BLU: Color32 = rgb(60, 110, 200);
const SKY: Color32 = rgb(150, 200, 240);
const INK: Color32 = rgb(80, 80, 80);
// look: a colour of the pictures
const WHT: Color32 = Color32::WHITE;
const GRY: Color32 = rgb(150, 150, 150);
const CRM: Color32 = rgb(214, 60, 50);

/// The dark mode shows the dark lines of a picture lighter.
fn tone(c: Color32) -> Color32 {
    match c {
        _ if !more::pal().dark => c,
        INK => rgb(185, 185, 185),
        BLU => rgb(100, 155, 240),
        _ => c,
    }
}

/// Draws the small pictures on a 16x16 grid: `o` is the top-left corner, `k` the size factor.
struct Pen<'a> {
    p: &'a egui::Painter,
    o: Pos2,
    k: f32,
}

impl Pen<'_> {
    fn at(&self, (x, y): (f32, f32)) -> Pos2 {
        self.o + vec2(x, y) * self.k
    }

    fn disc(&self, x: f32, y: f32, r: f32, c: Color32) {
        self.p.circle_filled(self.at((x, y)), r * self.k, tone(c));
    }

    fn ring(&self, x: f32, y: f32, r: f32, c: Color32) {
        self.p.circle_stroke(self.at((x, y)), r * self.k, Stroke::new(1.5 * self.k, tone(c)));
    }

    /// A filled outline of any form; `PathShape` alone would only fill it right when it bulges outwards.
    fn shape(&self, pts: &[(f32, f32)], c: Color32) {
        let mid = pts.iter().fold(egui::Vec2::ZERO, |s, p| s + vec2(p.0, p.1)) / pts.len() as f32;
        let (mut m, c) = (egui::Mesh::default(), tone(c));
        m.colored_vertex(self.at((mid.x, mid.y)), c);
        for p in pts {
            m.colored_vertex(self.at(*p), c);
        }
        let n = pts.len() as u32;
        (0..n).for_each(|i| m.add_triangle(0, i + 1, (i + 1) % n + 1));
        self.p.add(Shape::mesh(m));
    }

    fn arrow(&self, a: (f32, f32), b: (f32, f32), c: Color32) {
        let (from, to) = (self.at(a), self.at(b));
        let dir = (to - from).normalized() * self.k;
        let neck = to - dir * 4.0;
        self.p.line_segment([from, neck], Stroke::new(2.0 * self.k, tone(c)));
        self.p.add(Shape::convex_polygon(
            vec![to, neck + dir.rot90() * 3.2, neck - dir.rot90() * 3.2],
            tone(c),
            Stroke::NONE,
        ));
    }

    fn plus(&self, x: f32, y: f32, c: Color32) {
        self.b(x - 3.0, y - 0.9, 6.0, 1.8, c);
        self.b(x - 0.9, y - 3.0, 1.8, 6.0, c);
    }

    fn cross(&self, x: f32, y: f32) {
        self.l(x - 2.5, y - 2.5, x + 2.5, y + 2.5, CRM);
        self.l(x + 2.5, y - 2.5, x - 2.5, y + 2.5, CRM);
    }

    fn drive(&self) {
        self.b(1.0, 9.0, 14.0, 5.0, GRY);
        self.b(2.0, 10.0, 12.0, 1.0, WHT);
        self.b(11.0, 12.0, 2.0, 1.0, GRN);
    }

    fn b(&self, x: f32, y: f32, w: f32, h: f32, c: Color32) {
        self.p.rect_filled(Rect::from_min_size(self.o + vec2(x, y) * self.k, vec2(w, h) * self.k), 0.0, tone(c));
    }

    fn page(&self, x: f32, y: f32, edge: Color32) {
        self.p.rect(
            Rect::from_min_size(self.o + vec2(x, y) * self.k, vec2(9.0, 11.0) * self.k),
            0.0,
            WHT,
            Stroke::new(1.0, tone(edge)),
            StrokeKind::Inside,
        );
    }

    fn l(&self, x0: f32, y0: f32, x1: f32, y1: f32, c: Color32) {
        self.p.line_segment(
            [self.o + vec2(x0, y0) * self.k, self.o + vec2(x1, y1) * self.k],
            Stroke::new(1.5 * self.k, tone(c)),
        );
    }

    fn tri(&self, pts: [(f32, f32); 3], c: Color32) {
        self.p.add(Shape::convex_polygon(
            pts.iter().map(|(x, y)| self.o + vec2(*x, *y) * self.k).collect(),
            tone(c),
            Stroke::NONE,
        ));
    }

    fn folder(&self) {
        // A tab, a light lip and a shaded face stay distinct at sixteen pixels.
        self.b(0.0, 2.0, 7.0, 3.0, rgb(232, 161, 17));
        self.b(1.0, 2.0, 5.0, 1.0, rgb(255, 193, 26));
        self.b(0.0, 4.0, 16.0, 10.0, YEL2);
        self.b(1.0, 4.0, 14.0, 1.0, rgb(255, 235, 159));
        self.b(1.0, 5.0, 14.0, 1.0, rgb(255, 248, 208));
        for row in 0..8 {
            self.b(1.0, 6.0 + row as f32, 14.0, 1.0, rgb(255, 227 - 6 * row, 131 - 14 * row));
        }
        self.b(1.0, 14.0, 14.0, 1.0, rgb(206, 151, 42));
    }

    fn star(&self, x: f32, y: f32) {
        self.l(x, y - 3.0, x, y + 3.0, CRM);
        self.l(x - 3.0, y, x + 3.0, y, CRM);
        self.l(x - 2.0, y - 2.0, x + 2.0, y + 2.0, CRM);
        self.l(x + 2.0, y - 2.0, x - 2.0, y + 2.0, CRM);
    }

    fn tree(&self) {
        self.l(3.0, 3.0, 3.0, 13.0, INK);
        self.l(3.0, 7.0, 8.0, 7.0, INK);
        self.l(3.0, 13.0, 8.0, 13.0, INK);
        self.b(1.0, 1.0, 5.0, 3.0, YEL);
        self.b(7.0, 5.5, 5.0, 3.0, YEL);
        self.b(7.0, 11.5, 5.0, 3.0, YEL);
    }

    fn archive(&self, unpack: bool) {
        self.b(1.0, 5.0, 14.0, 10.0, rgb(130, 94, 40));
        self.b(2.0, 6.0, 12.0, 8.0, YEL);
        self.b(2.0, 6.0, 12.0, 1.0, rgb(255, 241, 161));
        self.b(1.0, 9.0, 14.0, 1.0, rgb(148, 105, 35));
        self.b(7.0, 5.0, 2.0, 10.0, rgb(152, 108, 38));
        let color = if unpack { GRN } else { CRM };
        self.b(7.0, 0.0, 2.0, 6.0, color);
        self.tri(
            if unpack { [(4.0, 4.0), (8.0, 0.0), (12.0, 4.0)] } else { [(4.0, 3.0), (8.0, 7.0), (12.0, 3.0)] },
            color,
        );
    }

    fn net(&self, label: &str) {
        self.p.text(
            self.o + vec2(8.0, 0.0) * self.k,
            Align2::CENTER_TOP,
            label,
            FontId::proportional(7.5 * self.k),
            tone(BLU),
        );
        self.b(1.0, 10.0, 5.0, 4.0, BLU);
        self.b(10.0, 10.0, 5.0, 4.0, BLU);
        self.l(6.0, 12.0, 10.0, 12.0, INK);
    }

    /// Two arrows chasing each other around a circle.
    fn arrows(&self) {
        for half in 0..2 {
            let a0 = half as f32 * std::f32::consts::PI + 0.5;
            let c = self.o + vec2(8.0, 8.0) * self.k;
            let pts: Vec<Pos2> =
                (0..=8).map(|s| a0 + s as f32 * 0.26).map(|a: f32| c + 5.5 * self.k * vec2(a.cos(), a.sin())).collect();
            let (a, end) = (a0 + 8.0 * 0.26, pts[8]);
            self.p.add(Shape::line(pts, Stroke::new(2.0 * self.k, GRN)));
            let (tan, nor) = (vec2(-a.sin(), a.cos()), vec2(a.cos(), a.sin()));
            self.p.add(Shape::convex_polygon(
                vec![end + tan * 4.5 * self.k, end + nor * 3.5 * self.k, end - nor * 3.5 * self.k],
                GRN,
                Stroke::NONE,
            ));
        }
    }

    fn checker(&self) {
        for cx in 0..3 {
            for ry in 0..4 {
                self.b(
                    1.0 + cx as f32 * 5.0,
                    1.0 + ry as f32 * 4.0,
                    4.0,
                    2.5,
                    if (cx + ry) % 2 == 0 { YEL } else { BLU },
                );
            }
        }
    }

    fn stripes(&self) {
        for ry in 0..4 {
            self.b(1.0, 1.0 + ry as f32 * 4.0, 4.0, 2.5, if ry % 2 == 0 { YEL } else { BLU });
            self.b(7.0, 1.5 + ry as f32 * 4.0, 8.0, 1.5, GRY);
        }
    }

    fn dots(&self) {
        for x in [1.0, 5.0] {
            for y in [1.0, 5.0] {
                self.b(x, y, 3.0, 3.0, BLU);
            }
        }
    }

    /// The picture `ic` (the numbers are the ones of the picture library of the program).
    fn draw(&self, ic: u8) {
        match ic {
            0 => self.arrows(),
            1 => self.checker(),
            2 => self.stripes(),
            3 => {
                self.b(1.0, 2.0, 14.0, 12.0, INK);
                self.b(3.0, 4.0, 10.0, 8.0, SKY);
                self.b(3.0, 9.0, 10.0, 3.0, GRN);
            }
            4 => self.tree(),
            5 => {
                self.tree();
                self.tri([(12.0, 1.0), (16.0, 4.0), (12.0, 7.0)], GRN);
            }
            6 => {
                self.star(6.0, 6.0);
                self.b(9.0, 10.0, 3.0, 3.0, INK);
                self.b(13.0, 10.0, 2.0, 3.0, INK);
                self.b(9.0, 14.0, 3.0, 1.0, INK);
            }
            7 => {
                self.tri([(1.0, 8.0), (8.0, 2.0), (8.0, 14.0)], INK);
                self.b(8.0, 5.5, 6.0, 5.0, INK);
            }
            8 => {
                self.tri([(15.0, 8.0), (8.0, 2.0), (8.0, 14.0)], INK);
                self.b(2.0, 5.5, 6.0, 5.0, INK);
            }
            9 => self.archive(false),
            10 => self.archive(true),
            11 => self.net("FTP"),
            12 => self.net("URL"),
            13 => {
                self.b(1.0, 3.0, 6.0, 11.0, INK);
                self.b(9.0, 3.0, 6.0, 11.0, INK);
                self.b(7.0, 5.0, 2.0, 4.0, INK);
                self.b(2.0, 11.0, 4.0, 2.0, SKY);
                self.b(10.0, 11.0, 4.0, 2.0, SKY);
            }
            14 => {
                self.l(1.0, 4.0, 9.0, 4.0, BLU);
                self.l(1.0, 8.0, 7.0, 8.0, BLU);
                self.l(1.0, 12.0, 9.0, 12.0, BLU);
                self.l(14.0, 2.0, 9.0, 13.0, CRM);
            }
            15 => {
                self.b(1.0, 1.0, 6.0, 5.0, YEL);
                self.b(9.0, 10.0, 6.0, 5.0, YEL);
                self.l(8.0, 3.0, 12.0, 3.0, GRN);
                self.tri([(11.0, 0.5), (14.5, 3.0), (11.0, 5.5)], GRN);
                self.l(4.0, 12.0, 8.0, 12.0, BLU);
                self.tri([(5.0, 9.5), (1.5, 12.0), (5.0, 14.5)], BLU);
            }
            16 => {
                self.b(2.0, 2.0, 12.0, 13.0, rgb(196, 150, 90));
                self.b(4.0, 5.0, 8.0, 9.0, WHT);
                self.b(5.0, 1.0, 6.0, 3.0, GRY);
                self.l(5.0, 8.0, 11.0, 8.0, BLU);
                self.l(5.0, 11.0, 11.0, 11.0, BLU);
            }
            17 => {
                self.b(3.0, 1.0, 10.0, 14.0, SKY);
                self.b(3.0, 1.0, 10.0, 2.5, BLU);
                self.l(5.0, 7.0, 11.0, 7.0, WHT);
                self.l(5.0, 10.0, 11.0, 10.0, WHT);
            }
            18 => {
                self.page(2.0, 1.0, BLU);
                self.p.circle_stroke(self.o + vec2(9.5, 9.5) * self.k, 3.0 * self.k, Stroke::new(1.5 * self.k, BLU));
                self.l(11.5, 11.5, 15.0, 15.0, BLU);
            }
            19 => {
                self.page(2.0, 1.0, BLU);
                self.l(14.0, 3.0, 8.0, 13.0, CRM);
            }
            20 => {
                self.page(1.0, 1.0, BLU);
                self.page(6.0, 4.0, BLU);
            }
            21 => {
                self.page(1.0, 1.0, CRM);
                self.page(6.0, 4.0, BLU);
            }
            22 => {
                self.folder();
                self.b(8.0, 3.0, 8.0, 3.0, BLU);
                self.b(10.0, 1.0, 4.0, 7.0, BLU);
                self.b(9.0, 4.0, 6.0, 1.0, WHT);
                self.b(11.0, 2.0, 2.0, 5.0, WHT);
            }
            23 => self.folder(),
            24 => {
                self.p.rect(
                    Rect::from_min_size(self.o + vec2(3.0, 1.0) * self.k, vec2(10.0, 14.0) * self.k),
                    0.0,
                    WHT,
                    Stroke::new(1.0, GRY),
                    StrokeKind::Inside,
                );
                self.l(5.5, 5.0, 10.5, 5.0, rgb(200, 200, 200));
                self.l(5.5, 8.0, 10.5, 8.0, rgb(200, 200, 200));
                self.l(5.5, 11.0, 10.5, 11.0, rgb(200, 200, 200));
            }
            // a special folder, a folder that is no folder of the file system, a program
            26 => {
                self.folder();
                self.b(8.0, 8.0, 6.0, 5.0, BLU);
                self.b(9.0, 9.0, 4.0, 1.0, WHT);
            }
            27 => {
                self.folder();
                self.b(1.0, 12.0, 14.0, 2.0, BLU);
            }
            28 => {
                self.b(1.0, 2.0, 14.0, 12.0, INK);
                self.b(2.0, 5.0, 12.0, 8.0, WHT);
                self.b(2.0, 3.0, 12.0, 2.0, BLU);
            }
            // the plain pictures: folder, file, drive
            29 => {
                self.b(1.0, 2.0, 6.0, 3.0, YEL2);
                self.b(1.0, 4.0, 14.0, 10.0, YEL2);
                self.b(2.0, 5.0, 12.0, 8.0, WHT);
            }
            30 => self.page(3.5, 2.0, GRY),
            31 => {
                self.b(1.0, 8.0, 14.0, 5.0, GRY);
                self.b(2.0, 9.0, 12.0, 1.0, WHT);
            }
            _ => self.draw_more(ic),
        }
    }

    /// A waste bin.
    fn bin(&self) {
        self.b(3.0, 5.0, 10.0, 10.0, GRY);
        self.b(2.0, 3.0, 12.0, 2.0, INK);
        self.b(6.0, 1.0, 4.0, 2.0, INK);
        for x in [5.0, 7.5, 10.0] {
            self.b(x, 7.0, 1.0, 6.0, WHT);
        }
    }

    /// A gear wheel.
    fn gear(&self) {
        for n in 0..8 {
            let a = n as f32 * std::f32::consts::FRAC_PI_4;
            self.l(8.0 + 3.0 * a.cos(), 8.0 + 3.0 * a.sin(), 8.0 + 7.0 * a.cos(), 8.0 + 7.0 * a.sin(), INK);
        }
        self.disc(8.0, 8.0, 4.8, INK);
        self.disc(8.0, 8.0, 2.0, WHT);
    }

    /// A tab with a plus, or with a cross.
    fn tab_mark(&self, add: bool) {
        self.b(1.0, 6.0, 14.0, 8.0, GRY);
        self.b(2.0, 3.0, 6.0, 4.0, GRY);
        self.b(3.0, 4.0, 4.0, 3.0, WHT);
        self.b(2.0, 7.0, 12.0, 6.0, WHT);
        if add {
            self.plus(11.5, 4.0, GRN);
        } else {
            self.cross(11.5, 4.0);
        }
    }

    /// The dots of a selection with a plus or a minus.
    fn dots_mark(&self, add: bool) {
        self.dots();
        self.b(1.0, 9.0, 3.0, 3.0, BLU);
        if add {
            self.plus(11.5, 10.5, GRN);
        } else {
            self.b(8.5, 9.8, 6.0, 1.8, CRM);
        }
    }

    /// A sheet with the number sign.
    fn number_sheet(&self) {
        self.page(3.0, 2.0, GRY);
        for d in [0.0, 3.0] {
            self.l(5.0, 6.0 + d, 10.5, 6.0 + d, BLU);
            self.l(6.3 + d * 0.9, 4.0, 5.8 + d * 0.9, 11.0, BLU);
        }
    }

    /// A drive on the network; `off` = crossed out.
    fn net_drive(&self, off: bool) {
        self.drive();
        self.b(7.2, 2.0, 1.6, 6.0, BLU);
        self.b(2.0, 3.5, 12.0, 1.6, BLU);
        if off {
            self.cross(8.0, 4.3);
        }
    }

    /// A crescent moon.
    fn moon(&self) {
        // a disc without the part a second one covers, line by line
        for row in 0..26 {
            let y = 1.5 + row as f32 * 0.5;
            let half = |mid: f32, r: f32| (r * r - (y - mid).powi(2)).max(0.0).sqrt();
            let (a, b, cut) = (8.0 - half(8.0, 6.5), 8.0 + half(8.0, 6.5), half(5.5, 5.5));
            self.b(a, y, (if cut > 0.0 { b.min(11.0 - cut) } else { b } - a).max(0.0), 0.5, INK);
        }
    }

    /// A blue disc with an arrow up, or with a question mark.
    fn ball(&self, up: bool) {
        self.disc(8.0, 8.0, 7.0, BLU);
        if up {
            self.b(7.0, 6.0, 2.0, 6.0, WHT);
            self.tri([(4.0, 8.0), (8.0, 3.5), (12.0, 8.0)], WHT);
        } else {
            let font = FontId::proportional(12.0 * self.k);
            self.p.text(self.o + vec2(8.0, 8.0) * self.k, Align2::CENTER_CENTER, "?", font, WHT);
        }
    }

    /// A magnifying glass with a plus or a minus.
    fn magnifier(&self, plus: bool) {
        self.ring(6.5, 6.5, 4.5, INK);
        self.l(10.0, 10.0, 14.5, 14.5, INK);
        self.b(4.0, 5.8, 5.0, 1.5, BLU);
        if plus {
            self.b(5.8, 4.0, 1.5, 5.0, BLU);
        }
    }

    /// The pictures of the commands that are not on the standard bars.
    fn draw_more(&self, ic: u8) {
        match ic {
            32 => {
                self.l(3.0, 3.0, 13.0, 13.0, CRM);
                self.l(13.0, 3.0, 3.0, 13.0, CRM);
                self.l(3.7, 2.3, 13.7, 12.3, CRM);
                self.l(12.3, 2.3, 2.3, 12.3, CRM);
            }
            33 => self.bin(),
            34 => self.shape(
                &[
                    (8.0, 1.0),
                    (10.0, 6.0),
                    (15.0, 6.3),
                    (11.2, 9.6),
                    (12.5, 14.8),
                    (8.0, 12.0),
                    (3.5, 14.8),
                    (4.8, 9.6),
                    (1.0, 6.3),
                    (6.0, 6.0),
                ],
                YEL2,
            ),
            35 => {
                self.ring(8.0, 8.0, 6.0, BLU);
                self.l(8.0, 4.0, 8.0, 8.0, INK);
                self.l(8.0, 8.0, 11.0, 10.0, INK);
            }
            36 => {
                self.tri([(8.0, 1.0), (15.0, 8.0), (1.0, 8.0)], CRM);
                self.b(3.0, 8.0, 10.0, 7.0, YEL);
                self.b(6.5, 10.0, 3.0, 5.0, INK);
            }
            37 => {
                self.folder();
                self.b(7.0, 8.0, 2.0, 5.0, GRN);
                self.tri([(4.0, 9.0), (8.0, 4.5), (12.0, 9.0)], GRN);
            }
            38 => {
                self.drive();
                self.l(10.5, 1.0, 5.5, 7.0, INK);
            }
            39 => {
                self.b(1.0, 2.0, 14.0, 12.0, INK);
                self.b(2.0, 4.0, 12.0, 9.0, rgb(30, 30, 30));
                self.l(3.5, 6.0, 6.0, 8.0, WHT);
                self.l(6.0, 8.0, 3.5, 10.0, WHT);
                self.l(7.5, 10.5, 11.5, 10.5, WHT);
            }
            40 => self.gear(),
            41 => {
                self.page(3.0, 2.0, BLU);
                self.b(7.0, 4.0, 1.5, 1.5, BLU);
                self.b(7.0, 6.5, 1.5, 4.5, BLU);
            }
            42 => {
                self.page(0.0, 2.0, BLU);
                self.page(7.0, 2.0, BLU);
                self.b(5.0, 6.0, 6.0, 1.5, CRM);
                self.b(5.0, 9.0, 6.0, 1.5, CRM);
            }
            43 => {
                self.arrow((2.0, 5.0), (14.0, 5.0), GRN);
                self.arrow((14.0, 11.0), (2.0, 11.0), BLU);
            }
            44 => {
                self.b(1.0, 2.0, 6.0, 12.0, SKY);
                self.b(9.0, 2.0, 6.0, 12.0, SKY);
                self.b(5.0, 6.0, 6.0, 1.5, INK);
                self.b(5.0, 9.0, 6.0, 1.5, INK);
            }
            45 | 46 => self.tab_mark(ic == 45),
            47 => {
                self.shape(&[(1.0, 2.0), (15.0, 2.0), (9.5, 8.0), (6.5, 8.0)], BLU);
                self.b(6.5, 8.0, 3.0, 6.0, BLU);
            }
            48 | 49 => self.dots_mark(ic == 48),
            50 => {
                self.shape(
                    &[
                        (0.5, 8.0),
                        (4.5, 4.0),
                        (8.0, 3.0),
                        (11.5, 4.0),
                        (15.5, 8.0),
                        (11.5, 12.0),
                        (8.0, 13.0),
                        (4.5, 12.0),
                    ],
                    INK,
                );
                self.shape(
                    &[
                        (2.0, 8.0),
                        (5.0, 5.2),
                        (8.0, 4.3),
                        (11.0, 5.2),
                        (14.0, 8.0),
                        (11.0, 10.8),
                        (8.0, 11.7),
                        (5.0, 10.8),
                    ],
                    WHT,
                );
                self.disc(8.0, 8.0, 2.8, BLU);
            }
            51 => {
                self.b(4.0, 1.0, 8.0, 5.0, WHT);
                self.l(4.0, 1.0, 12.0, 1.0, GRY);
                self.b(1.0, 5.0, 14.0, 6.0, INK);
                self.b(4.0, 9.0, 8.0, 6.0, WHT);
                self.l(5.5, 11.0, 10.5, 11.0, GRY);
                self.l(5.5, 13.0, 10.5, 13.0, GRY);
                self.b(12.0, 6.5, 1.5, 1.5, GRN);
            }
            52 => {
                self.ring(8.0, 5.5, 3.5, INK);
                self.b(3.0, 7.0, 10.0, 8.0, YEL2);
                self.b(7.2, 9.5, 1.6, 3.0, INK);
            }
            53 => self.number_sheet(),
            54 => {
                self.b(6.0, 1.0, 4.0, 4.0, BLU);
                self.arrow((8.0, 5.0), (3.0, 11.0), INK);
                self.arrow((8.0, 5.0), (13.0, 11.0), INK);
                self.b(1.0, 12.0, 4.0, 3.0, SKY);
                self.b(11.0, 12.0, 4.0, 3.0, SKY);
            }
            55 => {
                self.b(1.0, 1.0, 4.0, 3.0, SKY);
                self.b(11.0, 1.0, 4.0, 3.0, SKY);
                self.arrow((3.0, 4.0), (7.0, 10.0), INK);
                self.arrow((13.0, 4.0), (9.0, 10.0), INK);
                self.b(5.0, 11.0, 6.0, 4.0, BLU);
            }
            56 | 57 => self.net_drive(ic == 57),
            58 => {
                self.tri([(8.0, 2.0), (14.0, 9.0), (2.0, 9.0)], INK);
                self.b(2.0, 11.0, 12.0, 2.5, INK);
            }
            59 => {
                self.shape(
                    &[(1.0, 2.0), (15.0, 2.0), (15.0, 11.0), (7.0, 11.0), (3.5, 15.0), (4.0, 11.0), (1.0, 11.0)],
                    YEL,
                );
                self.l(3.5, 5.0, 12.5, 5.0, INK);
                self.l(3.5, 8.0, 10.0, 8.0, INK);
            }
            60 => {
                self.page(3.0, 2.0, GRY);
                self.b(1.0, 8.0, 7.0, 7.0, WHT);
                self.arrow((2.0, 14.0), (7.0, 9.0), BLU);
            }
            61 => {
                self.b(1.0, 2.0, 14.0, 9.0, INK);
                self.b(2.0, 3.0, 12.0, 7.0, SKY);
                self.b(6.0, 11.0, 4.0, 2.0, INK);
                self.b(4.0, 13.0, 8.0, 1.5, INK);
            }
            62 => {
                for (n, w) in [4.0, 7.0, 10.0, 13.0].into_iter().enumerate() {
                    self.b(1.0, 2.0 + 3.3 * n as f32, w, 2.0, BLU);
                }
            }
            63 => self.moon(),
            64 | 65 => self.ball(ic == 65),
            66 => {
                self.l(4.0, 1.0, 10.0, 11.0, GRY);
                self.l(12.0, 1.0, 6.0, 11.0, GRY);
                self.ring(4.5, 12.5, 2.2, CRM);
                self.ring(11.5, 12.5, 2.2, CRM);
            }
            67 => {
                self.b(2.0, 2.0, 10.0, 12.0, rgb(196, 150, 90));
                self.b(4.0, 1.0, 6.0, 3.0, GRY);
                self.b(6.0, 6.0, 9.0, 9.0, BLU);
                self.b(7.0, 7.0, 7.0, 7.0, WHT);
                self.l(8.5, 9.5, 12.5, 9.5, GRY);
                self.l(8.5, 12.0, 12.5, 12.0, GRY);
            }
            68 => {
                self.shape(&[(8.0, 1.0), (14.0, 3.0), (13.0, 10.0), (8.0, 15.0), (3.0, 10.0), (2.0, 3.0)], BLU);
                self.shape(&[(8.0, 1.0), (14.0, 3.0), (13.0, 10.0), (8.0, 15.0)], YEL);
            }
            69 => {
                self.b(1.0, 2.0, 14.0, 12.0, GRY);
                for (x, w) in [(2.0, 5.0), (8.0, 3.0), (12.0, 2.0)] {
                    self.b(x, 3.0, w, 2.0, BLU);
                    self.b(x, 6.0, w, 7.0, WHT);
                }
            }
            70 => {
                self.b(1.0, 2.0, 14.0, 12.0, GRY);
                self.b(2.0, 3.0, 5.0, 10.0, WHT);
                self.b(8.0, 3.0, 6.0, 10.0, SKY);
                self.ring(10.5, 7.5, 2.0, INK);
                self.l(12.0, 9.0, 13.5, 11.0, INK);
            }
            71 => {
                for y in [2.0, 6.5, 11.0] {
                    self.b(1.0, y, 9.0, 3.0, SKY);
                }
                self.arrow((13.0, 2.0), (13.0, 14.0), GRN);
            }
            72 => {
                self.b(1.0, 4.0, 14.0, 9.0, INK);
                for x in [2.5, 5.5, 8.5, 11.5] {
                    self.b(x, 5.5, 2.0, 2.0, WHT);
                }
                self.b(4.0, 9.5, 8.0, 2.0, WHT);
            }
            73 => {
                self.b(2.0, 1.0, 9.0, 14.0, BLU);
                self.b(3.5, 3.0, 6.0, 5.0, WHT);
                self.arrow((7.0, 11.0), (15.0, 11.0), CRM);
            }
            74 => {
                self.disc(6.0, 5.0, 3.0, BLU);
                self.shape(&[(1.0, 14.0), (2.0, 10.0), (6.0, 8.5), (10.0, 10.0), (11.0, 14.0)], BLU);
                self.plus(12.5, 5.0, GRN);
            }
            75 => {
                self.b(2.0, 2.0, 12.0, 12.0, INK);
                self.b(3.0, 3.0, 10.0, 10.0, SKY);
                self.b(5.0, 3.0, 6.0, 4.0, WHT);
                self.b(5.0, 9.0, 6.0, 4.0, INK);
            }
            76 => {
                self.b(1.0, 3.0, 14.0, 3.0, GRY);
                self.b(1.0, 6.0, 14.0, 8.0, WHT);
                self.l(1.0, 14.0, 15.0, 14.0, GRY);
                self.b(3.0, 8.0, 6.0, 1.5, BLU);
                self.b(3.0, 11.0, 9.0, 1.5, BLU);
            }
            77 | 78 => self.magnifier(ic == 77),
            79 => {
                self.page(3.0, 2.0, GRY);
                self.tri([(5.0, 5.0), (11.0, 8.0), (5.0, 11.0)], GRN);
            }
            80 => {
                self.b(2.0, 3.0, 12.0, 11.0, WHT);
                self.b(2.0, 3.0, 12.0, 3.0, CRM);
                for (x, y) in [(4.0, 8.0), (7.0, 8.0), (10.0, 8.0), (4.0, 11.0), (7.0, 11.0)] {
                    self.b(x, y, 2.0, 2.0, GRY);
                }
            }
            _ => {
                self.b(1.0, 8.0, 14.0, 5.0, GRY);
                self.b(2.0, 9.0, 12.0, 1.0, WHT);
                self.b(11.0, 11.0, 2.0, 1.0, GRN);
                self.dots();
            }
        }
    }
}

/// The same pictures `k` times as big; a picture library of the user's own goes first.
pub fn icon_at(p: &egui::Painter, r: Rect, ic: u8, k: f32) {
    let o = (r.center() - vec2(8.0, 8.0) * k).round();
    if more::lib_icon(p, Rect::from_min_size(o, vec2(16.0, 16.0) * k), ic) {
        return;
    }
    Pen { p, o, k }.draw(ic);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pictures_name_real_commands() {
        let bad: Vec<_> = OF.iter().filter(|(n, c)| *n >= PICS || cmds::cmd_of(c).is_none()).collect();
        assert!(bad.is_empty(), "{bad:?}");
        assert_eq!((pic_of(Cmd::Pack), cmds::cmd_of("cm_Delete").and_then(pic_of)), (Some(9), Some(32)));
    }
}
