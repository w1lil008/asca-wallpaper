//! GLES 3 renderer implementing the ASCA pixel rule (spec 4.3) in a fragment shader.
use crate::asca::{Anim, Atlas};
use glow::HasContext;

const VERT: &str = "#version 300 es
void main() { gl_Position = vec4(vec2((gl_VertexID << 1) & 2, gl_VertexID & 2) * 2.0 - 1.0, 0.0, 1.0); }";

const FRAG: &str = "#version 300 es
precision highp float;
precision highp int;
precision highp usampler2D;
precision highp usampler2DArray;
uniform usampler2D glyphs, fg, bg, xmap, ymap;
uniform usampler2DArray atlas;
uniform int height;
out vec4 color;
void main() {
    uvec2 x = texelFetch(xmap, ivec2(int(gl_FragCoord.x), 0), 0).rg;
    uvec2 y = texelFetch(ymap, ivec2(height - 1 - int(gl_FragCoord.y), 0), 0).rg;
    ivec2 cell = ivec2(x.r, y.r);
    uvec2 g = texelFetch(glyphs, cell, 0).rg;
    uint cov = texelFetch(atlas, ivec3(x.g, y.g, g.r + 256u * g.g), 0).r;
    uvec3 c = (texelFetch(fg, cell, 0).rgb * cov + texelFetch(bg, cell, 0).rgb * (255u - cov) + 127u) / 255u;
    color = vec4(vec3(c) / 255.0, 1.0);
}";

/// (cell, offset within cell) for every pixel along one axis; edges round half to even.
pub(crate) fn axis_map(total: usize, parts: usize) -> Vec<u8> {
    let edge = |i: usize| {
        let (q, r) = (i * total / parts, i * total % parts);
        q + usize::from(2 * r > parts || (2 * r == parts && q % 2 == 1))
    };
    let mut out = Vec::with_capacity(total * 4);
    for i in 0..parts {
        for u in 0..edge(i + 1) - edge(i) {
            out.extend_from_slice(&(i as u16).to_le_bytes());
            out.extend_from_slice(&(u as u16).to_le_bytes());
        }
    }
    out
}

pub struct Renderer { gl: glow::Context, cells: [glow::Texture; 3], cols: i32, rows: i32 }

unsafe fn texture(gl: &glow::Context, unit: u32, target: u32) -> Result<glow::Texture, String> {
    unsafe {
        let t = gl.create_texture()?;
        gl.active_texture(glow::TEXTURE0 + unit);
        gl.bind_texture(target, Some(t));
        gl.tex_parameter_i32(target, glow::TEXTURE_MIN_FILTER, glow::NEAREST as i32);
        gl.tex_parameter_i32(target, glow::TEXTURE_MAG_FILTER, glow::NEAREST as i32);
        Ok(t)
    }
}

impl Renderer {
    pub fn new(gl: glow::Context, anim: &Anim, atlas: &Atlas) -> Result<Self, String> {
        unsafe {
            let program = gl.create_program()?;
            for (kind, src) in [(glow::VERTEX_SHADER, VERT), (glow::FRAGMENT_SHADER, FRAG)] {
                let shader = gl.create_shader(kind)?;
                gl.shader_source(shader, src);
                gl.compile_shader(shader);
                if !gl.get_shader_compile_status(shader) { return Err(gl.get_shader_info_log(shader)); }
                gl.attach_shader(program, shader);
            }
            gl.link_program(program);
            if !gl.get_program_link_status(program) { return Err(gl.get_program_info_log(program)); }
            gl.use_program(Some(program));
            for (unit, name) in ["glyphs", "fg", "bg", "xmap", "ymap", "atlas"].iter().enumerate() {
                gl.uniform_1_i32(gl.get_uniform_location(program, name).as_ref(), unit as i32);
            }
            gl.uniform_1_i32(gl.get_uniform_location(program, "height").as_ref(), atlas.h as i32);
            let vao = gl.create_vertex_array()?;
            gl.bind_vertex_array(Some(vao));
            gl.pixel_store_i32(glow::UNPACK_ALIGNMENT, 1);
            gl.viewport(0, 0, atlas.w as i32, atlas.h as i32);

            let (cols, rows) = (anim.cols as i32, anim.rows as i32);
            let mut cells = Vec::new();
            for (unit, format) in [glow::RG8UI, glow::RGB8UI, glow::RGB8UI].into_iter().enumerate() {
                cells.push(texture(&gl, unit as u32, glow::TEXTURE_2D)?);
                gl.tex_storage_2d(glow::TEXTURE_2D, 1, format, cols, rows);
            }
            for (unit, total, parts) in [(3, atlas.w, anim.cols), (4, atlas.h, anim.rows)] {
                texture(&gl, unit, glow::TEXTURE_2D)?;
                gl.tex_storage_2d(glow::TEXTURE_2D, 1, glow::RG16UI, total as i32, 1);
                gl.tex_sub_image_2d(glow::TEXTURE_2D, 0, 0, 0, total as i32, 1, glow::RG_INTEGER, glow::UNSIGNED_SHORT,
                    glow::PixelUnpackData::Slice(Some(&axis_map(total, parts))));
            }
            texture(&gl, 5, glow::TEXTURE_2D_ARRAY)?;
            let (cw, ch, n) = (atlas.cw as i32, atlas.ch as i32, atlas.glyphs as i32);
            gl.tex_storage_3d(glow::TEXTURE_2D_ARRAY, 1, glow::R8UI, cw, ch, n);
            gl.tex_sub_image_3d(glow::TEXTURE_2D_ARRAY, 0, 0, 0, 0, cw, ch, n, glow::RED_INTEGER, glow::UNSIGNED_BYTE,
                glow::PixelUnpackData::Slice(Some(&atlas.cov)));

            match gl.get_error() {
                glow::NO_ERROR => Ok(Renderer { gl, cells: cells.try_into().unwrap(), cols, rows }),
                e => Err(format!("GL setup error {e:#x}")),
            }
        }
    }

    pub fn draw(&self, anim: &Anim) {
        let planes = [(&anim.glyph, glow::RG_INTEGER), (&anim.fg, glow::RGB_INTEGER), (&anim.bg, glow::RGB_INTEGER)];
        unsafe {
            for (unit, (data, format)) in planes.into_iter().enumerate() {
                self.gl.active_texture(glow::TEXTURE0 + unit as u32);
                self.gl.bind_texture(glow::TEXTURE_2D, Some(self.cells[unit]));
                self.gl.tex_sub_image_2d(glow::TEXTURE_2D, 0, 0, 0, self.cols, self.rows, format, glow::UNSIGNED_BYTE,
                    glow::PixelUnpackData::Slice(Some(data)));
            }
            self.gl.draw_arrays(glow::TRIANGLES, 0, 3);
        }
    }

    /// The drawn picture as a PPM, top row first. Call before swapping buffers.
    pub fn ppm(&self, w: usize, h: usize) -> Vec<u8> {
        let mut rgba = vec![0u8; w * h * 4];
        unsafe {
            self.gl.read_pixels(0, 0, w as i32, h as i32, glow::RGBA, glow::UNSIGNED_BYTE,
                glow::PixelPackData::Slice(Some(&mut rgba)));
        }
        let mut out = format!("P6\n{w} {h}\n255\n").into_bytes();
        for row in rgba.chunks_exact(w * 4).rev() {
            row.chunks_exact(4).for_each(|p| out.extend_from_slice(&p[..3]));
        }
        out
    }
}
