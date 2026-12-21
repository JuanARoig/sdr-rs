const COLORMAPS: &[&str] = &[
    include_str!("../../assets/colormaps/classic.json"),
    include_str!("../../assets/colormaps/classic_green.json"),
    include_str!("../../assets/colormaps/electric.json"),
    include_str!("../../assets/colormaps/gqrx.json"),
    include_str!("../../assets/colormaps/greyscale.json"),
    include_str!("../../assets/colormaps/inferno.json"),
    include_str!("../../assets/colormaps/magma.json"),
    include_str!("../../assets/colormaps/plasma.json"),
    include_str!("../../assets/colormaps/smoke.json"),
    include_str!("../../assets/colormaps/temper_colors.json"),
    include_str!("../../assets/colormaps/turbo.json"),
    include_str!("../../assets/colormaps/viridis.json"),
    include_str!("../../assets/colormaps/vivid.json"),
    include_str!("../../assets/colormaps/websdr.json"),
];
const BANDPLANS: &[&str] = &[
    include_str!("../../assets/bandplans/australia.json"),
    include_str!("../../assets/bandplans/austria.json"),
    include_str!("../../assets/bandplans/belgium.json"),
    include_str!("../../assets/bandplans/brazil.json"),
    include_str!("../../assets/bandplans/canada.json"),
    include_str!("../../assets/bandplans/china.json"),
    include_str!("../../assets/bandplans/france.json"),
    include_str!("../../assets/bandplans/general.json"),
    include_str!("../../assets/bandplans/germany-mobile-lte-bands.json"),
    include_str!("../../assets/bandplans/germany-mobile-networks.json"),
    include_str!("../../assets/bandplans/germany.json"),
    include_str!("../../assets/bandplans/indonesia.json"),
    include_str!("../../assets/bandplans/ireland.json"),
    include_str!("../../assets/bandplans/italy.json"),
    include_str!("../../assets/bandplans/netherlands.json"),
    include_str!("../../assets/bandplans/qo-100.json"),
    include_str!("../../assets/bandplans/republic-of-korea.json"),
    include_str!("../../assets/bandplans/russia.json"),
    include_str!("../../assets/bandplans/slovakia.json"),
    include_str!("../../assets/bandplans/turkey.json"),
    include_str!("../../assets/bandplans/united-kingdom.json"),
    include_str!("../../assets/bandplans/usa.json"),
];
use eframe::egui::Color32;
use serde::Deserialize;

#[derive(Deserialize)]
pub struct Plan {
    pub name: String,
    pub bands: Vec<Band>,
}
#[derive(Deserialize)]
pub struct Band {
    #[serde(default, rename = "type")]
    pub kind: String,
    pub name: String,
    pub start: f64,
    pub end: f64,
}
#[derive(Deserialize)]
struct Map {
    name: String,
    map: Vec<String>,
}
pub struct Palette {
    pub name: String,
    pub colors: Vec<Color32>,
}
fn parse_plan(s: &str) -> anyhow::Result<Plan> {
    let mut p: Plan = serde_json::from_str(s)?;
    // Some upstream plans contain individual entries with reversed limits.
    p.bands.retain(|b| b.start >= 0. && b.start < b.end);
    anyhow::ensure!(
        !p.name.trim().is_empty() && !p.bands.is_empty(),
        "Invalid band plan"
    );
    Ok(p)
}
pub fn load() -> (Vec<Plan>, Vec<Palette>) {
    let plans = BANDPLANS.iter().map(|s| parse_plan(s).unwrap()).collect();
    let maps = COLORMAPS
        .iter()
        .map(|s| parse_palette(serde_json::from_str(s).unwrap()).unwrap())
        .collect();
    (plans, maps)
}
fn parse_palette(Map { name, map }: Map) -> anyhow::Result<Palette> {
    anyhow::ensure!(
        !name.is_empty() && (2..=4096).contains(&map.len()),
        "Invalid palette"
    );
    let stops: Vec<_> = map
        .iter()
        .map(|s| Color32::from_hex(s).map_err(|_| anyhow::anyhow!("Invalid color")))
        .collect::<anyhow::Result<_>>()?;
    let colors = (0..256)
        .map(|v| {
            let t = v as f32 / 255. * (stops.len() - 1) as f32;
            let (a, b) = (stops[t.floor() as usize], stops[t.ceil() as usize]);
            let ch = |i: usize| (a[i] as f32 * (1. - t.fract()) + b[i] as f32 * t.fract()) as u8;
            Color32::from_rgb(ch(0), ch(1), ch(2))
        })
        .collect();
    Ok(Palette { name, colors })
}
pub struct Theme {
    pub name: String,
    colors: std::collections::BTreeMap<String, Color32>,
}
impl Theme {
    pub fn apply(&self, v: &mut eframe::egui::Visuals) {
        for (key, c) in &self.colors {
            match key.as_str() {
                "Text" => v.override_text_color = Some(*c),
                "WindowBg" => {
                    v.window_fill = *c;
                    v.panel_fill = *c;
                }
                "FrameBg" => v.extreme_bg_color = *c,
                "Button" => {
                    v.widgets.inactive.bg_fill = *c;
                    v.widgets.inactive.weak_bg_fill = *c;
                }
                "ButtonHovered" => {
                    v.widgets.hovered.bg_fill = *c;
                    v.widgets.hovered.weak_bg_fill = *c;
                }
                "ButtonActive" => v.widgets.active.bg_fill = *c,
                "TextSelectedBg" => v.selection.bg_fill = *c,
                "CheckMark" => v.selection.stroke.color = *c,
                "Border" => v.window_stroke.color = *c,
                _ => {}
            }
        }
    }
}
#[derive(Default)]
pub struct Resources {
    pub themes: Vec<Theme>,
    pub plans: Vec<Plan>,
    pub palettes: Vec<Palette>,
}
pub fn read_dir(root: &std::path::Path) -> anyhow::Result<Resources> {
    use anyhow::{Context, ensure};
    use std::{fs, io::Read};
    let mut out = Resources::default();
    ensure!(root.is_dir(), "Choose a resource folder");
    let mut total = 0;
    for sub in ["themes", "bandplans", "colormaps"] {
        let dir = root.join(sub);
        if !dir.exists() {
            continue;
        }
        let mut files = fs::read_dir(dir)?.collect::<std::io::Result<Vec<_>>>()?;
        files.sort_by_key(|f| f.file_name());
        for f in files {
            let path = f.path();
            if !f.file_type()?.is_file()
                || !path
                    .extension()
                    .is_some_and(|x| x.eq_ignore_ascii_case("json"))
            {
                continue;
            }
            let mut s = String::new();
            fs::File::open(&path)?
                .take(2_097_153)
                .read_to_string(&mut s)?;
            total += s.len();
            ensure!(
                s.len() <= 2_097_152 && total <= 16_777_216,
                "Resource files too large"
            );
            match sub {
                "bandplans" => {
                    let p = parse_plan(&s).with_context(|| path.display().to_string())?;
                    out.plans.push(p);
                }
                "colormaps" => out.palettes.push(parse_palette(serde_json::from_str(&s)?)?),
                _ => {
                    let v: serde_json::Value = serde_json::from_str(&s)?;
                    let name = v["name"]
                        .as_str()
                        .context("Missing theme name")?
                        .to_string();
                    let mut colors = std::collections::BTreeMap::new();
                    for (k, v) in v.as_object().context("Invalid theme")? {
                        if let Some(hex) = v.as_str().filter(|s| s.starts_with('#')) {
                            colors.insert(
                                k.clone(),
                                Color32::from_hex(hex)
                                    .map_err(|_| anyhow::anyhow!("Invalid {k}"))?,
                            );
                        }
                    }
                    ensure!(
                        !colors.is_empty() && out.themes.len() < 252,
                        "Invalid or excess themes"
                    );
                    out.themes.push(Theme { name, colors });
                }
            }
        }
    }
    ensure!(
        total > 0,
        "Choose a directory containing themes, bandplans or colormaps"
    );
    Ok(out)
}
#[test]
fn embedded_assets() {
    let (plans, palettes) = load();
    assert_eq!(plans.len(), 22);
    assert_eq!(palettes.len(), 14);
    let files = read_dir(&std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("assets")).unwrap();
    assert_eq!(files.plans.len(), plans.len());
    assert_eq!(files.palettes.len(), palettes.len());
    for plan in files.plans {
        assert!(plan.bands.iter().all(|b| b.start < b.end));
    }
}

#[test]
fn custom_resources_and_invalid_color() -> anyhow::Result<()> {
    use std::fs;
    let root = std::env::temp_dir().join(format!("sdr-rs-themes-{}", std::process::id()));
    fs::create_dir(&root)?;
    for folder in ["bandplans", "themes", "colormaps"] {
        fs::create_dir(root.join(folder))?;
    }
    fs::write(
        root.join("bandplans/local.json"),
        r#"{"name":"FM","bands":[{"name":"FM","start":88000000,"end":108000000}]}"#,
    )?;
    fs::write(
        root.join("colormaps/blue.json"),
        r##"{"name":"Blue","map":["#000000","#0000FF"]}"##,
    )?;
    let theme = root.join("themes/test.json");
    fs::write(&theme, r##"{"name":"Test","Text":"#00FF00FF"}"##)?;
    let assets = read_dir(&root)?;
    assert_eq!(assets.plans[0].bands[0].end, 108000000.);
    assert_eq!(assets.palettes[0].colors[255], Color32::BLUE);
    let mut style = eframe::egui::Visuals::dark();
    assets.themes[0].apply(&mut style);
    assert_eq!(style.override_text_color, Some(Color32::GREEN));
    fs::write(theme, r##"{"name":"Test","Text":"#GG"}"##)?;
    assert!(read_dir(&root).is_err());
    fs::remove_dir_all(root)?;
    Ok(())
}
