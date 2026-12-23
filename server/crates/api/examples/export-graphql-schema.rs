// SPDX-License-Identifier: AGPL-3.0-or-later

//! Export GraphQL SDL or the canonical MCP tool catalog (`--mcp-tools`)
//! without starting the server or connecting to backing services.

use std::io::{self, Write};

fn main() -> io::Result<()> {
  let mut args = std::env::args().skip(1);
  match args.next().as_deref() {
    None => io::stdout()
      .lock()
      .write_all(myoxus_api::export_graphql_schema().as_bytes()),
    Some("--mcp-tools") if args.next().is_none() => io::stdout()
      .lock()
      .write_all(myoxus_api::export_mcp_tools_json().as_bytes()),
    _ => {
      eprintln!("Usage: export-graphql-schema [--mcp-tools]");
      std::process::exit(2);
    }
  }
}
