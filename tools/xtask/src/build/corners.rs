//! Compile the pinned renderer's shaders in a private build directory.
//! GPUI_SHADERS_DIR is the upstream build script's supported bytecode input.
//! Never edit the Cargo source cache or distribute a second renderer.
use super::{WINDOWS, target_dir};
use crate::common::{cargo, checked, digest, file_digest};
use anyhow::{Context, Result, ensure};
use std::{
    env, fs,
    path::{Path, PathBuf},
    process::Command,
};

const PROFILE: &str = include_str!("corners.hlsl");
const MODULES: [&str; 8] = [
    "quad",
    "opaque_quad",
    "shadow",
    "path_tile",
    "underline",
    "monochrome_sprite",
    "subpixel_sprite",
    "polychrome_sprite",
];

fn replace(s: &mut String, old: &str, new: &str) -> Result<()> {
    ensure!(
        s.matches(old).count() == 1,
        "Check the pinned GPUI shader at {old}"
    );
    *s = s.replacen(old, new, 1);
    Ok(())
}

fn adapt(name: &str, s: &mut String) -> Result<()> {
    match name {
        "shaders" => {
            let a = s
                .find("float quad_sdf_impl(")
                .context("Missing GPUI shape function")?;
            let b = s.find("float quad_sdf(").context("Missing GPUI mask")?;
            ensure!(a < b, "Unexpected GPUI shader order");
            s.replace_range(a..b, PROFILE);
            for source in ["corner_radii", "quad.corner_radii"] {
                let line =
                    format!("float corner_radius = pick_corner_radius(center_to_point, {source});");
                replace(
                    s,
                    &line,
                    &format!(
                        "{line}\n    bool disc = tf_disc(half_size,corner_radius);\n    corner_radius = tf_run(half_size,corner_radius);"
                    ),
                )?;
            }
            for op in ["return", "float outer_sdf ="] {
                replace(
                    s,
                    &format!("{op} quad_sdf_impl(corner_center_to_point, corner_radius);"),
                    &format!("{op} tf_sdf(corner_center_to_point,corner_radius,disc);"),
                )?;
            }
            replace(
                s,
                "float quarter_ellipse_sdf(float2 pt, float2 radii)",
                "float quarter_ellipse_sdf(float2 pt, float2 radii, bool disc)",
            )?;
            replace(
                s,
                "float2 circle_vec = pt / radii;",
                "float2 circle_vec = pt / max(radii,.0001);",
            )?;
            replace(s, "length(circle_vec) - 1.0", "tf_sdf(circle_vec,1.,disc)")?;
            replace(
                s,
                "quarter_ellipse_sdf(corner_center_to_point, ellipse_radii);",
                "quarter_ellipse_sdf(corner_center_to_point, ellipse_radii, disc);",
            )?;
            // A wide Gaussian already has its own smooth contour. Blend
            // narrow contact shadows into the same profile as the sharp mask.
            replace(
                s,
                "float d = d_pos + d_neg - r1;",
                r#"float d = d_pos + d_neg - r1;
    float run = tf_run(prepared.shape.xy, r1);
    float contact = tf_sdf(p0 + (run-r1), run, tf_disc(prepared.shape.xy,r1));
    d = lerp(d,contact,smoothstep(2.,8.,r1*s_inv));"#,
            )?;
        }
        "glass" => {
            replace(
                s,
                "float2 v = abs(uv-center)*global_viewport_size/glass_scale - half_extent + 34.;",
                "float run = tf_run(half_extent,34.); float2 v = abs(uv-center)*global_viewport_size/glass_scale - half_extent + run;",
            )?;
            replace(
                s,
                "length(max(v,0.)) + min(max(v.x,v.y),0.) - 34.",
                "tf_sdf(v,run,false)",
            )?;
            replace(
                s,
                "float2 v = abs(p) - half_size + radius + inset*glass_scale;",
                "float2 v = abs(p) - half_size + tf_run(half_size,radius) + inset*glass_scale;",
            )?;
            replace(
                s,
                "radius-length(max(v,0.))-min(max(v.x,v.y),0.)",
                "-tf_sdf(v,tf_run(half_size,radius),tf_disc(half_size,radius))",
            )?;
            replace(
                s,
                "float2 v = abs(p) - half_size + radius;",
                "float2 v = abs(p) - half_size + tf_run(half_size,radius);",
            )?;
            replace(s, "float2 outer = max(v,0.);", "float2 surface_normal;")?;
            replace(
                s,
                "radius - length(outer) - min(max(v.x,v.y),0.)",
                "-tf_corner(v,tf_run(half_size,radius),tf_disc(half_size,radius),surface_normal)",
            )?;
            replace(
                s,
                "(max(v.x,v.y) > 0. ? outer/max(.0001,length(outer)) : face)",
                "surface_normal",
            )?;
        }
        "loupe" => {
            replace(
                s,
                "float2 v=abs(p)-half_size+radius;",
                "float2 v=abs(p)-half_size+tf_run(half_size,radius);",
            )?;
            replace(s, "float2 corner=max(v,0.);", "float2 surface_normal;")?;
            replace(
                s,
                "radius-length(corner)-min(max(v.x,v.y),0.)",
                "-tf_corner(v,tf_run(half_size,radius),tf_disc(half_size,radius),surface_normal)",
            )?;
            replace(
                s,
                "(max(v.x,v.y)>0.?corner/max(.001,length(corner)):axis)",
                "surface_normal",
            )?;
        }
        _ => {}
    }
    Ok(())
}

fn source() -> Result<PathBuf> {
    let out = cargo()
        .args([
            "metadata",
            "--locked",
            "--format-version",
            "1",
            "--filter-platform",
            WINDOWS,
        ])
        .output()?;
    ensure!(
        out.status.success(),
        "Reading renderer source: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let meta: serde_json::Value = serde_json::from_slice(&out.stdout)?;
    let packages = meta["packages"]
        .as_array()
        .context("Missing Cargo metadata")?;
    let manifest = packages
        .iter()
        .find(|p| p["name"] == "gpui_renderer_d3d11")
        .and_then(|p| p["manifest_path"].as_str())
        .context("Missing GPUI renderer source")?;
    Ok(Path::new(manifest)
        .parent()
        .context("Missing GPUI source directory")?
        .join("src"))
}

fn fxc() -> Result<PathBuf> {
    if let Some(path) = env::var_os("GPUI_FXC_PATH") {
        return Ok(path.into());
    }
    find_msvc_tools::find_windows_sdk("x86_64")
        .context("Missing Windows SDK")?
        .path()
        .map(|p| p.join("fxc.exe"))
        .find(|p| p.is_file())
        .context("Missing Windows shader compiler")
}

pub(super) fn configure(cmd: &mut Command) -> Result<()> {
    let src = source()?;
    let compiler = fxc()?;
    let mut key = file_digest(&compiler)?;
    let mut inputs = Vec::new();
    for name in ["shaders", "glass", "loupe", "effects"] {
        let file = format!("{name}.hlsl");
        let mut code = fs::read_to_string(src.join(&file))?.replace("\r\n", "\n");
        adapt(name, &mut code)?;
        key.push_str(&digest(&code));
        inputs.push((file, code));
    }
    let root = target_dir().join("studio-shaders");
    let dir = root.join(digest(key));
    if !dir.exists() {
        fs::create_dir_all(&root)?;
        let work = tempfile::tempdir_in(&root)?;
        for (name, code) in inputs {
            fs::write(work.path().join(name), code)?;
        }
        for module in MODULES {
            for (stage, profile) in [("vertex", "vs"), ("fragment", "ps")] {
                checked(Command::new(&compiler).current_dir(work.path()).args([
                    "/nologo",
                    "/O3",
                    "/T",
                    &format!("{profile}_4_1"),
                    "/E",
                    &format!("{module}_{stage}"),
                    "/Fo",
                    &format!("{module}_{profile}.cso"),
                    "shaders.hlsl",
                ]))?;
            }
        }
        if let Err(e) = fs::rename(work.path(), &dir)
            && !dir.is_dir()
        {
            return Err(e.into());
        }
    }
    cmd.env("GPUI_SHADERS_DIR", dir);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn corner_matches_straight_through_third_order() {
        // On x=1 the distance defect must be quartic as the tangent
        // coordinate halves. A circular arc would give a ratio near four.
        let f = |y: f64| {
            let len = 1.0_f64.hypot(y);
            let a = (y / (len * len)).powi(2);
            len * (1. + 0.5 * a * (a - 1.))
        };
        assert!(PROFILE.contains("float f = 1. + .5*a*(a-1.);"));
        for y in [0.04, 0.02, 0.01] {
            let ratio = (f(y) - 1.) / (f(y / 2.) - 1.);
            assert!((15.9..16.1).contains(&ratio));
        }
        let old = 1. - 1. / 2_f64.sqrt();
        let new = 1.333 * (1. - 1. / f(1.));
        assert!((old - new).abs() < 0.001);
        let mut last = 0.;
        for i in 1..=1000 {
            let x = i as f64 / 1000.;
            let slope = (f(x) - f(x - 0.001)) * 1000.;
            assert!(slope > last, "corner lost convexity at {x}");
            last = slope;
        }
    }
    #[test]
    fn changed_shader_anchors_fail_closed() {
        for text in ["", "xyxy"] {
            assert!(replace(&mut text.to_owned(), "xy", "new").is_err());
        }
        assert!(adapt("shaders", &mut String::new()).is_err());
    }
}
