pub fn generate_typescript(num_functions: usize, fields_per_interface: usize) -> String {
    let mut source = String::new();

    source.push_str(&format!(
        "interface Data {{\n{}}}\n\n",
        (0..fields_per_interface)
            .map(|i| format!("  field_{i}: string;\n"))
            .collect::<String>()
    ));

    for i in 0..num_functions {
        source.push_str(&format!(
            "function func_{i}(arg: Data): Data {{\n  const result = arg;\n"
        ));
        source.push_str(&format!(
            "  if (result.field_0) {{\n    console.log(result.field_0);\n  }}\n"
        ));
        source.push_str("  return result;\n}\n\n");
    }

    source
}

pub fn generate_with_modifications(
    num_functions: usize,
    fields_per_interface: usize,
    modify_percent: usize,
) -> (String, String) {
    let original = generate_typescript(num_functions, fields_per_interface);

    let mut modified = String::new();
    let modify_count = (num_functions * modify_percent) / 100;

    modified.push_str(&format!(
        "interface Data {{\n{}}}\n\n",
        (0..fields_per_interface)
            .map(|i| format!("  field_{i}: string;\n"))
            .collect::<String>()
    ));

    for i in 0..num_functions {
        if i < modify_count {
            modified.push_str(&format!(
                "function func_{i}_renamed(arg: Data, extra: number): Data {{\n  const result = arg;\n"
            ));
            modified.push_str("  return result;\n}\n\n");
        } else {
            modified.push_str(&format!(
                "function func_{i}(arg: Data): Data {{\n  const result = arg;\n"
            ));
            modified.push_str(&format!(
                "  if (result.field_0) {{\n    console.log(result.field_0);\n  }}\n"
            ));
            modified.push_str("  return result;\n}\n\n");
        }
    }

    (original, modified)
}

pub fn approximate_line_count(num_functions: usize, fields_per_interface: usize) -> usize {
    fields_per_interface + 2 + (num_functions * 5)
}
