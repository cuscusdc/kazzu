# Kazzu demo glass renderer

Based on femtovg 0.28.0 (upstream licenses retained). Changes are gated by the `kazzu-liquid-glass` Cargo feature, enabled only by kazzu-universal-demo.

The OpenGL FillBlur composite samples the live captured backdrop with a rounded slab SDF normal and Snell refraction (IOR 1.45). Foreground glyphs render later and stay sharp. WGPU and unmodified viewer previews retain upstream blur. Slint renders this pass through `backdrop-blur` on glass surfaces.

Changed files: Cargo.toml, src/filters.rs, src/renderer/opengl/program.rs, src/renderer/opengl/main-fs.glsl. Geometry assumes unrotated rounded panels; this demo uses those only.
