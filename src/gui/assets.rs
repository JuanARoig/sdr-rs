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
pub fn load() -> (Vec<Plan>, Vec<Palette>) {
    let plans = BANDPLANS
        .iter()
        .map(|s| serde_json::from_str(s).unwrap())
        .collect();
    let maps = COLORMAPS
        .iter()
        .map(|s| {
            let Map { name, map } = serde_json::from_str(s).unwrap();
            let stops: Vec<_> = map.iter().map(|s| Color32::from_hex(s).unwrap()).collect();
            let colors = (0..256)
                .map(|v| {
                    let t = v as f32 / 255. * (stops.len() - 1) as f32;
                    let a = stops[t.floor() as usize];
                    let b = stops[t.ceil() as usize];
                    let ch =
                        |i: usize| (a[i] as f32 * (1. - t.fract()) + b[i] as f32 * t.fract()) as u8;
                    Color32::from_rgb(ch(0), ch(1), ch(2))
                })
                .collect();
            Palette { name, colors }
        })
        .collect();
    (plans, maps)
}
#[test]
fn embedded_assets() {
    let (plans, palettes) = load();
    assert_eq!(plans.len(), 22);
    assert_eq!(palettes.len(), 14);
}
