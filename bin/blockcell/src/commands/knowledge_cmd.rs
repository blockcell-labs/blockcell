use blockcell_core::Paths;
use blockcell_storage::knowledge_graph::{self, open_read_only, DEFAULT_GRAPH};

/// Show knowledge graph statistics.
pub async fn stats(graph_name: Option<String>) -> anyhow::Result<()> {
    let name = graph_name.as_deref().unwrap_or(DEFAULT_GRAPH);
    let Some(reader) = open_read_only(&Paths::new_configured(), name)? else {
        println!("Knowledge graph '{}' not found.", name);
        println!("Use `blockcell knowledge list-graphs` to see available graphs.");
        return Ok(());
    };
    let stats = reader.stats()?;
    println!();
    println!("📊 Knowledge graph: {}", name);
    println!("  Entities: {}", stats["entity_count"]);
    println!("  Relations: {}", stats["relation_count"]);
    if let Some(types) = stats["entity_types"]
        .as_array()
        .filter(|types| !types.is_empty())
    {
        println!();
        println!("  Entity type distribution:");
        for entry in types.iter().take(10) {
            println!(
                "    {:<20} {}",
                entry["type"].as_str().unwrap_or_default(),
                entry["count"]
            );
        }
    }
    println!();
    Ok(())
}

/// Search entities in a knowledge graph.
pub async fn search(query: &str, graph_name: Option<String>, limit: usize) -> anyhow::Result<()> {
    let name = graph_name.as_deref().unwrap_or(DEFAULT_GRAPH);
    let Some(reader) = open_read_only(&Paths::new_configured(), name)? else {
        println!("Knowledge graph '{}' not found.", name);
        return Ok(());
    };
    let results = reader.search(query, limit)?;
    if results.is_empty() {
        println!("No entities matching '{}' found.", query);
        return Ok(());
    }
    println!();
    println!("🔍 Search results: '{}' ({} found)", query, results.len());
    println!();
    for result in results {
        println!("  📌 {}", result);
    }
    println!();
    Ok(())
}

/// Export a knowledge graph.
pub async fn export(
    graph_name: Option<String>,
    format: &str,
    output: Option<String>,
) -> anyhow::Result<()> {
    let name = graph_name.as_deref().unwrap_or(DEFAULT_GRAPH);
    let Some(reader) = open_read_only(&Paths::new_configured(), name)? else {
        anyhow::bail!("Knowledge graph '{}' not found.", name);
    };
    let content = reader.export(format)?;

    match output {
        Some(path) => {
            std::fs::write(&path, &content)?;
            println!("✓ Exported to: {}", path);
        }
        None => {
            println!("{}", content);
        }
    }

    Ok(())
}

/// List all knowledge graphs.
pub async fn list_graphs() -> anyhow::Result<()> {
    let graphs = knowledge_graph::list_graphs(&Paths::new_configured())?;
    if graphs.is_empty() {
        println!("(No knowledge graphs)");
        return Ok(());
    }

    println!();
    println!("📚 Knowledge graphs ({} total)", graphs.len());
    println!();

    for (name, size) in &graphs {
        println!("  📊 {:<30} ({} KB)", name, size / 1024);
    }
    println!();

    Ok(())
}
