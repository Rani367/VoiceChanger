//! All shaders must translate for both systems. The HLSL is what Direct3D's compiler will be
//! given on Windows; this proves it can be produced, not that it was run there.
use naga::{
    back::{hlsl, msl},
    valid::{Capabilities, ValidationFlags, Validator},
};
use vc_ui::{render::shader_sources, voice};

#[test]
fn every_shader_translates_to_hlsl_and_msl() {
    let custom = voice::sources();
    let custom: Vec<(&str, &str)> = custom.iter().map(|(n, s)| (*n, s.as_str())).collect();
    for (name, source) in shader_sources(&custom) {
        let module =
            naga::front::wgsl::parse_str(&source).unwrap_or_else(|e| panic!("{name}: {}", e.emit_to_string(&source)));
        let info = Validator::new(ValidationFlags::all(), Capabilities::empty())
            .validate(&module)
            .unwrap_or_else(|e| panic!("{name}: {e:?}"));
        let options =
            hlsl::Options { shader_model: hlsl::ShaderModel::V5_1, fake_missing_bindings: true, ..Default::default() };
        let pipeline = hlsl::PipelineOptions::default();
        let mut out = String::new();
        hlsl::Writer::new(&mut out, &options, &pipeline)
            .write(&module, &info, None)
            .unwrap_or_else(|e| panic!("{name} to HLSL: {e:?}"));
        // Direct3D refuses implicit derivatives inside loops, so nothing may sample with them.
        assert!(!out.contains(".Sample("), "{name} samples with implicit derivatives");
        assert!(out.contains("SV_Target"));
        let options = msl::Options { lang_version: (3, 0), fake_missing_bindings: true, ..Default::default() };
        msl::write_string(&module, &info, &options, &Default::default())
            .unwrap_or_else(|e| panic!("{name} to MSL: {e:?}"));
    }
}
