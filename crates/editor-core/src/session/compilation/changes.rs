use compiler::Options;

const WORK_MILLION: u64 = 1_000_000;

pub(super) fn describe(before: Options, after: Options) -> String {
    let settings = |options: Options| {
        let switch = |on: bool| if on { "on" } else { "off" }.to_owned();
        [
            ("lighting", options.lighting.label().to_owned()),
            (
                "indirect light",
                compiler::bounce_label(options.bounces).to_owned(),
            ),
            (
                "switchable light bounced onto models",
                switch(options.styled_model_bounces),
            ),
            ("sampling", options.sky_quality.label().to_owned()),
            ("brush smoothing", format!("{}°", options.smoothing_angle)),
            (
                "terrain normals",
                options.terrain_lighting_normals.label().to_owned(),
            ),
            (
                "static prop light",
                switch(options.bake_static_prop_vertices),
            ),
            (
                "light from static props",
                switch(options.reflect_static_props),
            ),
            ("refined probes", switch(options.refine_ambient_probes)),
            ("texture shadows", switch(options.brush_texture_shadows)),
            (
                "colored texture shadows",
                switch(options.colored_texture_shadows),
            ),
            ("visibility", options.visibility.label().to_owned()),
            ("physics", options.physics.label().to_owned()),
            ("reflections", switch(options.generate_reflections)),
            ("reflection bounces", options.reflection_bounces.to_string()),
            ("radar", options.radar_overview.setting()),
            ("sky packing", switch(options.pack_sky_assets)),
            ("liquid packing", switch(options.pack_water_assets)),
            ("prop packing", switch(options.pack_static_prop_assets)),
            ("order", options.postprocess_order.label().to_owned()),
            ("light work limit", work_label(options.lighting_work_limit)),
        ]
    };
    settings(before)
        .into_iter()
        .zip(settings(after))
        .filter(|(before, after)| before != after)
        .map(|(_, (name, value))| format!("{name}: {value}"))
        .collect::<Vec<_>>()
        .join(" · ")
}

fn work_label(units: u64) -> String {
    let billion = 1_000 * WORK_MILLION;
    if units >= billion && units.is_multiple_of(billion) {
        return format!("{} billion", units / billion);
    }
    let fraction = format!("{:06}", units % WORK_MILLION);
    let fraction = fraction.trim_end_matches('0');
    let point = if fraction.is_empty() { "" } else { "." };
    format!("{}{point}{fraction} million", units / WORK_MILLION)
}
