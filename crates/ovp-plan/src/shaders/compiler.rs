//! Only the body of one bounded, resource-free function comes from the package.
//! Resource bindings, sampling functions and both pipeline entry points belong to Studio.
use super::{invalid, Package};
use naga::{
    valid::{Capabilities, ValidationFlags, Validator},
    Module, ShaderStage,
};
use ovp_format::OvpResult;

fn without_comments(src: &str) -> OvpResult<String> {
    let mut out = String::new();
    let mut rest = src;
    while let Some((head, tail)) = rest.split_once('/') {
        out.push_str(head);
        if let Some(c) = tail.strip_prefix('/') {
            rest = c.split_once('\n').map(|v| v.1).unwrap_or("");
            out.push('\n');
        } else if let Some(c) = tail.strip_prefix('*') {
            let (inside, after) = c
                .split_once("*/")
                .ok_or_else(|| invalid("Unterminated shader comment"))?;
            out.push(' ');
            out.extend(inside.chars().filter(|c| *c == '\n'));
            rest = after;
        } else {
            out.push('/');
            rest = tail;
        }
    }
    out.push_str(rest);
    Ok(out)
}

fn check(p: &Package) -> OvpResult<String> {
    let src = without_comments(&p.source)?;
    let (head, body) = src
        .split_once('{')
        .ok_or_else(|| invalid("Expected an effect function body"))?;
    let signature: String = head.split_whitespace().collect();
    let expected = if p.wgsl() {
        "fneffect(uv:vec2<f32>)->vec4<f32>"
    } else {
        "vec4effect(vec2uv)"
    };
    if signature != expected {
        return Err(invalid(if p.wgsl() {
            "Use fn effect(uv: vec2<f32>) -> vec4<f32>"
        } else {
            "Use vec4 effect(vec2 uv)"
        }));
    }
    let body = body
        .trim_end()
        .strip_suffix('}')
        .ok_or_else(|| invalid("Expected a closing brace after effect"))?;
    let mut depth = 0_i32;
    let mut braces = 0_i32;
    let mut line = 1;
    let mut operators = 0;
    for c in body.chars() {
        match c {
            '(' => depth += 1,
            ')' => depth -= 1,
            '{' => braces += 1,
            '}' => braces -= 1,
            '\n' => line += 1,
            ';' => operators = 0,
            '+' | '-' | '*' | '/' | '%' | '!' | '~' | '&' | '|' | '^' | '?' | '=' | '<' | '>'
            | '.' => operators += 1,
            '#' | '[' | ']' | '@' | '\\' | '"' | '\'' | '\0' => {
                return Err(invalid(format!(
                    "Unsupported character {c:?} on line {line}"
                )))
            }
            _ => {}
        }
        if !(0..=24).contains(&depth) || !(0..=8).contains(&braces) || operators > 128 {
            return Err(invalid(format!(
                "Invalid or overly complex expression on line {line}"
            )));
        }
    }
    if depth != 0 || braces != 0 {
        return Err(invalid("Unbalanced parentheses or braces"));
    }
    let mut samples = 0;
    let mut branches = 0;
    for word in body
        .split(|c: char| !c.is_ascii_alphanumeric() && c != '_')
        .filter(|w| !w.is_empty())
    {
        if word == "if" {
            branches += 1;
            if branches > 16 {
                return Err(invalid("Use at most 16 conditionals per shader"));
            }
        }
        if word.len() > 80
            || word.to_ascii_lowercase().starts_with("ovp")
            || word.starts_with("gl_")
            || ["dFdx", "dFdy", "dpdx", "dpdy", "fwidth"]
                .iter()
                .any(|prefix| word.starts_with(prefix))
            || word.starts_with("texture")
            || word.starts_with("sampler")
            || word.starts_with("atomic")
            || matches!(
                word,
                "fn" | "effect"
                    | "main"
                    | "for"
                    | "do"
                    | "while"
                    | "loop"
                    | "continuing"
                    | "discard"
                    | "switch"
                    | "struct"
                    | "array"
                    | "ptr"
                    | "binding_array"
                    | "uniform"
                    | "layout"
                    | "shared"
                    | "buffer"
                    | "workgroup"
                    | "storage"
                    | "barrier"
                    | "override"
            )
        {
            return Err(invalid(format!("Unsupported shader token '{word}'")));
        }
        if matches!(word, "source" | "original" | "aux" | "previous") {
            samples += 1;
        }
        if word == "previous" && p.history() == 0 {
            return Err(invalid("Set history to 1 or 2 before using previous(uv)"));
        }
    }
    if samples > 16 {
        return Err(invalid("At most 16 image samples per pass"));
    }
    Ok(src)
}

pub(super) fn compile(p: &Package) -> OvpResult<Module> {
    // Keep malformed third-party input from unwinding into the UI or a GPU cache lock.
    std::panic::catch_unwind(|| compile_inner(p))
        .map_err(|_| invalid("Shader parsing failed. Simplify the expression and try again."))?
}

fn compile_inner(p: &Package) -> OvpResult<Module> {
    let code = check(p)?;
    let wg = p.wgsl();
    let mut defs = String::new();
    let mut setup = String::new();
    for (i, (name, c)) in p.controls().iter().enumerate() {
        let color = c["type"] == "color";
        let ty = match (wg, color) {
            (true, true) => "vec4<f32>",
            (true, false) => "f32",
            (false, true) => "vec4",
            _ => "float",
        };
        if wg {
            defs += &format!("var<private> {name}: {ty};\n")
        } else {
            defs += &format!("{ty} {name};\n")
        }
        setup += &format!(
            "{name}=ovpData.v[{}]{};\n",
            i + 3,
            if color { "" } else { ".x" }
        );
    }
    for (i, name) in ["source", "original", "aux", "previous"].iter().enumerate() {
        if wg {
            defs+=&format!("@group(0) @binding({}) var ovpTex{i}: texture_2d<f32>;\nfn {name}(uv: vec2<f32>)->vec4<f32>{{return textureSampleLevel(ovpTex{i},ovpSampler,uv,0.0);}}\n",i+2);
        } else {
            defs+=&format!("layout(set=0,binding={}) uniform texture2D ovpTex{i};\nvec4 {name}(vec2 uv){{return textureLod(sampler2D(ovpTex{i},ovpSampler),uv,0.0);}}\n",i+2);
        }
    }
    let header = if wg { WGSL } else { GLSL };
    let entry = if wg { WG_ENTRY } else { GL_ENTRY };
    let wrapped = format!(
        "{header}\n{defs}\n{code}\n{}\n{setup}\n{}",
        entry.0, entry.1
    );
    let prefix = header.lines().count() + defs.lines().count() + 1;
    let diagnostic = |msg: String| {
        invalid(format!(
            "{} shader (effect starts at generated line {}): {}",
            if wg { "WGSL" } else { "GLSL" },
            prefix + 1,
            msg.chars().take(1500).collect::<String>()
        ))
    };
    let module = if wg {
        naga::front::wgsl::parse_str(&wrapped)
            .map_err(|e| diagnostic(e.emit_to_string(&wrapped)))?
    } else {
        naga::front::glsl::Frontend::default()
            .parse(
                &naga::front::glsl::Options::from(ShaderStage::Fragment),
                &wrapped,
            )
            .map_err(|e| diagnostic(e.emit_to_string(&wrapped)))?
    };
    if module.entry_points.len() != 1
        || module
            .functions
            .iter()
            .any(|(_, f)| f.expressions.len() > 1024)
    {
        return Err(invalid("Shader exceeds the function budget"));
    }
    Validator::new(ValidationFlags::all(), Capabilities::empty())
        .validate(&module)
        .map_err(|e| diagnostic(e.emit_to_string(&wrapped)))?;
    Ok(module)
}

const GLSL: &str = r#"#version 450
layout(set=0,binding=0) uniform OvpFrame { vec4 v[11]; } ovpData;
layout(set=0,binding=1) uniform sampler ovpSampler;
layout(location=0) out vec4 ovpOut;
struct OvpAudio {float bass; float mid; float high; float beat; float rms;};
OvpAudio audio; float time; float progress; int passIndex; vec2 resolution;"#;
const GL_ENTRY: (&str, &str) = (
    r#"void main(){
    resolution=ovpData.v[0].xy; time=ovpData.v[0].z; progress=ovpData.v[0].w;
    audio=OvpAudio(ovpData.v[1].x,ovpData.v[1].y,ovpData.v[1].z,ovpData.v[1].w,ovpData.v[2].x);
    passIndex=int(ovpData.v[2].y);"#,
    r#"
    vec2 uv=gl_FragCoord.xy/resolution;
    ovpOut=mix(original(uv),clamp(effect(uv),0.0,1.0),ovpData.v[2].z);
}"#,
);
const WGSL: &str = r#"struct OvpFrame {v: array<vec4<f32>,11>}
@group(0) @binding(0) var<uniform> ovpData: OvpFrame;
@group(0) @binding(1) var ovpSampler: sampler;
struct OvpAudio {bass:f32, mid:f32, high:f32, beat:f32, rms:f32}
var<private> audio: OvpAudio;
var<private> time: f32;
var<private> progress: f32;
var<private> passIndex: i32;
var<private> resolution: vec2<f32>;"#;
const WG_ENTRY: (&str, &str) = (
    r#"@fragment fn main(@builtin(position) pos: vec4<f32>) -> @location(0) vec4<f32> {
    resolution=ovpData.v[0].xy; time=ovpData.v[0].z; progress=ovpData.v[0].w;
    audio=OvpAudio(ovpData.v[1].x,ovpData.v[1].y,ovpData.v[1].z,ovpData.v[1].w,ovpData.v[2].x);
    passIndex=i32(ovpData.v[2].y);"#,
    r#"
    let uv=pos.xy/resolution;
    return mix(original(uv),clamp(effect(uv),vec4<f32>(0.0),vec4<f32>(1.0)),ovpData.v[2].z);
}"#,
);
