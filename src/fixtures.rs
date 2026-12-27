// Representative compiler workload fixtures.
// Shared by benchmarks, profiling commands and CI smoke tests so that
// performance measurements use identical, reproducible inputs.

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WorkloadCategory {
    Tiny,
    Small,
    Medium,
    Large,
    Huge,
    Characteristic,
}

impl WorkloadCategory {
    pub fn name(&self) -> &'static str {
        match self {
            Self::Tiny => "tiny",
            Self::Small => "small",
            Self::Medium => "medium",
            Self::Large => "large",
            Self::Huge => "huge",
            Self::Characteristic => "characteristic",
        }
    }
}

#[derive(Debug, Clone)]
pub struct WorkloadFixture {
    pub name: &'static str,
    pub category: WorkloadCategory,
    pub source: String,
}

impl WorkloadFixture {
    pub fn bytes(&self) -> usize {
        self.source.len()
    }
}

pub fn tiny() -> String {
    "const x = 1;".to_string()
}

pub fn small() -> String {
    let mut src = String::new();
    for i in 0..20 {
        src.push_str(&format!("const a_{} = {}; const b_{} = a_{} + 10;\n", i, i * 2, i, i));
    }
    src
}

pub fn medium() -> String {
    let mut src = String::new();
    for i in 0usize..200 {
        src.push_str(&format!(
            "const item_{} = {} + {}; const total_{} = item_{} + item_{};\n",
            i,
            i,
            i * 2,
            i,
            i,
            i.saturating_sub(1)
        ));
    }
    src
}

pub fn large() -> String {
    generate_statements(5_000)
}

pub fn huge() -> String {
    generate_statements(20_000)
}

pub fn generate_statements(count: usize) -> String {
    let mut src = String::with_capacity(count * 32);
    for i in 0..count {
        src.push_str(&format!("const item_{} = {} + {};\n", i, i, i * 2));
    }
    src
}

pub fn many_declarations() -> String {
    let mut src = String::with_capacity(2_000 * 16);
    for i in 0..2_000 {
        src.push_str(&format!("let d_{} = {};\n", i, i));
    }
    src
}

pub fn deeply_nested_expressions() -> String {
    // Right-nested assignments exercise recursive expression parsing without
    // creating unbounded stack depth.
    let mut src = String::with_capacity(4_000);
    let depth = 150;
    src.push_str("let value = ");
    for i in 0..depth {
        src.push_str(&format!("x{} = ", i));
    }
    src.push('1');
    src.push_str(";\n");
    // Long left-associative binary chain.
    src.push_str("const shifted = a");
    for _ in 0..500 {
        src.push_str(" + b");
    }
    src.push_str(";\n");
    src
}

pub fn large_functions() -> String {
    let mut src = String::with_capacity(20_000);
    for f in 0..20 {
        src.push_str(&format!(
            "function handler_{f}(input, context) {{\n",
            f = f
        ));
        for line in 0..50 {
            src.push_str(&format!(
                "  const local_{line} = input + {line};\n",
                line = line
            ));
        }
        src.push_str("  return input;\n}\n");
    }
    src
}

pub fn large_object_literals() -> String {
    let mut src = String::with_capacity(4_000 * 12);
    for obj in 0..100 {
        src.push_str(&format!("const config_{} = {{ ", obj));
        for key in 0..100 {
            src.push_str(&format!("key_{}: {}, ", key, key));
        }
        src.push_str("retries: 3, timeout: 5000 };\n");
    }
    src
}

pub fn many_identifiers() -> String {
    let mut src = String::with_capacity(10_000);
    for i in 0..1_000 {
        src.push_str(&format!("const identifier_{} = identifier_{} + another_{};\n", i, i, i));
    }
    src
}

pub fn heavy_type_relationships() -> String {
    let mut src = String::with_capacity(10_000);
    for i in 0..500 {
        src.push_str(&format!(
            "const value_{}: Map<string, Array<number>> = {};\n",
            i, i
        ));
    }
    src
}

pub fn many_scopes() -> String {
    let mut src = String::with_capacity(10_000);
    for i in 0..200 {
        src.push_str(&format!(
            "function scope_{i}() {{ const inner_{i} = {i}; return inner_{i}; }}\n",
            i = i
        ));
    }
    src
}

pub fn large_generated_source() -> String {
    generate_statements(3_000)
}

pub fn error_heavy_source() -> String {
    let mut src = String::with_capacity(4_000);
    for i in 0..200 {
        // Unterminated string, invalid character, invalid number and duplicate declarations.
        src.push_str(&format!(
            "const bad_{i} = \"unterminated;\nconst bad_{i} = 0x;\nconst # = {i};\nconst missing_{i} = unknown_{i} + \"s\" - 1;\n",
            i = i
        ));
    }
    src
}

/// Representative workloads spanning size tiers and compiler characteristics.
pub fn representative_workloads() -> Vec<WorkloadFixture> {
    vec![
        WorkloadFixture {
            name: "tiny",
            category: WorkloadCategory::Tiny,
            source: tiny(),
        },
        WorkloadFixture {
            name: "small",
            category: WorkloadCategory::Small,
            source: small(),
        },
        WorkloadFixture {
            name: "medium",
            category: WorkloadCategory::Medium,
            source: medium(),
        },
        WorkloadFixture {
            name: "large",
            category: WorkloadCategory::Large,
            source: large(),
        },
        WorkloadFixture {
            name: "huge",
            category: WorkloadCategory::Huge,
            source: huge(),
        },
        WorkloadFixture {
            name: "many_declarations",
            category: WorkloadCategory::Characteristic,
            source: many_declarations(),
        },
        WorkloadFixture {
            name: "deeply_nested_expressions",
            category: WorkloadCategory::Characteristic,
            source: deeply_nested_expressions(),
        },
        WorkloadFixture {
            name: "large_functions",
            category: WorkloadCategory::Characteristic,
            source: large_functions(),
        },
        WorkloadFixture {
            name: "large_object_literals",
            category: WorkloadCategory::Characteristic,
            source: large_object_literals(),
        },
        WorkloadFixture {
            name: "many_identifiers",
            category: WorkloadCategory::Characteristic,
            source: many_identifiers(),
        },
        WorkloadFixture {
            name: "heavy_type_relationships",
            category: WorkloadCategory::Characteristic,
            source: heavy_type_relationships(),
        },
        WorkloadFixture {
            name: "many_scopes",
            category: WorkloadCategory::Characteristic,
            source: many_scopes(),
        },
        WorkloadFixture {
            name: "large_generated_source",
            category: WorkloadCategory::Characteristic,
            source: large_generated_source(),
        },
        WorkloadFixture {
            name: "error_heavy_source",
            category: WorkloadCategory::Characteristic,
            source: error_heavy_source(),
        },
    ]
}

/// Scaling workloads used to catch pathological growth in compile time.
pub fn scaling_workloads() -> Vec<WorkloadFixture> {
    [1_000usize, 5_000, 10_000, 50_000, 100_000]
        .into_iter()
        .map(|count| WorkloadFixture {
            name: match count {
                1_000 => "1k_statements",
                5_000 => "5k_statements",
                10_000 => "10k_statements",
                50_000 => "50k_statements",
                _ => "100k_statements",
            },
            category: WorkloadCategory::Characteristic,
            source: generate_statements(count),
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_fixtures_are_deterministic_and_non_empty() {
        let a = representative_workloads();
        let b = representative_workloads();
        assert_eq!(a.len(), b.len());
        for (x, y) in a.iter().zip(b.iter()) {
            assert!(!x.source.is_empty());
            assert_eq!(x.source, y.source);
            assert_eq!(x.bytes(), x.source.len());
        }
    }

    #[test]
    fn test_scaling_fixtures_increase_in_size() {
        let workloads = scaling_workloads();
        assert_eq!(workloads.len(), 5);
        for pair in workloads.windows(2) {
            assert!(pair[0].bytes() < pair[1].bytes());
        }
    }
}
