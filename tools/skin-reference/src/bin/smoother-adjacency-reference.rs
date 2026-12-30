//! Independent ordered private smoother adjacency reference: scan each vertex's
//! occurrences in face order. Do not call the production global edge-set solver.
use serde::Deserialize;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::{
    env, fs,
    io::{self, Write},
    path::PathBuf,
    process::ExitCode,
};
const FIXTURE: &str = "crates/m2m-skin-core/tests/fixtures/smoother-adjacency-oracle.json";
const SOURCES: [&str; 2] = ["BoneClassifier", "WeightSmoother"];
#[derive(Deserialize)]
struct Budget {
    max_vertices: usize,
    max_triangles: usize,
    max_directed_edges: usize,
}
#[derive(Deserialize)]
struct Input {
    name: String,
    vertex_count: usize,
    indices: Option<Vec<u32>>,
    budget: Budget,
}
fn neighbors(input: &Input) -> Result<Vec<Vec<u32>>, &'static str> {
    let indices = input.indices.as_deref().unwrap_or(&[]);
    if !indices.len().is_multiple_of(3) || indices.iter().any(|&v| v as usize >= input.vertex_count)
    {
        return Err("Cannot read properties of undefined (reading 'add')");
    }
    let mut rows = Vec::with_capacity(input.vertex_count);
    for vertex in 0..input.vertex_count {
        let mut row = Vec::new();
        for triangle in indices.as_chunks::<3>().0 {
            for corner in 0..3 {
                if triangle[corner] as usize == vertex {
                    for (index, &candidate) in triangle.iter().enumerate() {
                        if index != corner && !row.contains(&candidate) {
                            row.push(candidate);
                        }
                    }
                }
            }
        }
        rows.push(row);
    }
    Ok(rows)
}
fn native_error(input: &Input, rows: &Result<Vec<Vec<u32>>, &str>) -> Option<&'static str> {
    let indices = input.indices.as_deref().unwrap_or(&[]);
    if input.vertex_count > input.budget.max_vertices || u32::try_from(input.vertex_count).is_err()
    {
        Some("VertexBudget")
    } else if !indices.len().is_multiple_of(3) {
        Some("IncompleteTriangle")
    } else if indices.len() / 3 > input.budget.max_triangles {
        Some("TriangleBudget")
    } else if indices.iter().any(|&v| v as usize >= input.vertex_count) {
        Some("IndexOutOfRange")
    } else if rows
        .as_ref()
        .is_ok_and(|r| r.iter().map(Vec::len).sum::<usize>() > input.budget.max_directed_edges)
    {
        Some("EdgeBudget")
    } else {
        None
    }
}
fn run() -> io::Result<()> {
    let mut args = env::args_os().skip(1);
    let repo = args
        .next()
        .map(PathBuf::from)
        .unwrap_or(env::current_dir()?);
    let output = args.next().map(PathBuf::from);
    if args.next().is_some() {
        return Err(io::Error::other(
            "usage: smoother-adjacency-reference [repo-root [new-output-file]]",
        ));
    }
    let expected = fs::read_to_string(repo.join(FIXTURE))?;
    let parsed: Value = serde_json::from_str(&expected).map_err(io::Error::other)?;
    let mut source_sha = serde_json::Map::new();
    for name in SOURCES {
        let bytes = if name == "BoneClassifier" {
            m2m_skin_reference::historical_classifier_bytes(&repo)?
        } else {
            m2m_skin_reference::historical_smoother_bytes(&repo)?
        };
        let sha: String = Sha256::digest(bytes)
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect();
        if parsed["source_sha256"][name] != sha {
            return Err(io::Error::other(
                "Historical smoother source identity changed",
            ));
        }
        source_sha.insert(name.to_owned(), json!(sha));
    }
    if parsed["three_revision"] != "187" {
        return Err(io::Error::other("Historical Three revision changed"));
    }
    let mut cases = Vec::new();
    let mut accepted = 0;
    let mut refused = 0;
    for original in parsed["cases"]
        .as_array()
        .ok_or_else(|| io::Error::other("Missing historical adjacency inputs"))?
    {
        let input: Input = serde_json::from_value(original.clone()).map_err(io::Error::other)?;
        if input.vertex_count > 100_000 {
            return Err(io::Error::other(
                "Independent graph reference bound exceeded",
            ));
        }
        let rows = neighbors(&input);
        let error = native_error(&input, &rows);
        if error.is_some() {
            refused += 1
        } else {
            accepted += 1
        }
        let expected = match rows {
            Ok(rows) => json!({"neighbors":rows}),
            Err(message) => json!({"error":"TypeError","message":message}),
        };
        let row = json!({"name":input.name,"vertex_count":input.vertex_count,"indices":input.indices,"budget":original["budget"],"native_error":error,"expected":expected});
        if row != *original {
            return Err(io::Error::other(format!(
                "Original frozen adjacency differs: {}",
                row["name"]
            )));
        }
        cases.push(serde_json::to_string(&row).map_err(io::Error::other)?);
    }
    let meta=serde_json::to_string(&json!({"schema":"m2m-smoother-adjacency-oracle/v1","source_sha256":source_sha,"three_revision":"187"})).map_err(io::Error::other)?;
    let result = format!(
        "{},\"cases\":[\n{}\n]}}\n",
        meta.strip_suffix('}')
            .ok_or_else(|| io::Error::other("Missing metadata suffix"))?,
        cases.join(",\n")
    );
    if result != expected {
        return Err(io::Error::other(
            "Original frozen adjacency JSON serialization differs",
        ));
    }
    if let Some(path) = output {
        let mut f = fs::OpenOptions::new()
            .create_new(true)
            .write(true)
            .open(path)?;
        f.write_all(result.as_bytes())?;
    }
    println!("{} original smoother adjacency cases exact: {accepted} native accepted, {refused} refusals",cases.len());
    Ok(())
}
fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("{error}");
            ExitCode::FAILURE
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn first_order_and_self_edge() {
        let i = Input {
            name: "test".into(),
            vertex_count: 3,
            indices: Some(vec![2, 1, 1]),
            budget: Budget {
                max_vertices: 3,
                max_triangles: 1,
                max_directed_edges: 3,
            },
        };
        let result = neighbors(&i);
        assert_eq!(result, Ok(vec![vec![], vec![2, 1], vec![1]]));
        assert_eq!(native_error(&i, &result), None);
    }
}
