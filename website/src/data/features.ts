import connections from "../assets/shots/connections.png";
import editor from "../assets/shots/sql.png";
import grid from "../assets/shots/workspace.png";
import chart from "../assets/shots/chart.png";
import assistant from "../assets/shots/agent-approval.png";
import mcp from "../assets/shots/settings-mcp.png";
import palette from "../assets/shots/palette.png";

export const features = [
  {
    id: "connections", title: "Connection manager",
    image: connections, caption: "Saved connections grouped by project.",
    items: [
      ["Connection profiles", "Group, tag, star, and reorder profiles. Paste a connection URL to fill the form and test the connection before saving."],
      ["SSH and TLS", "Configure an SSH tunnel for a remote server. Choose the TLS mode supported by your database driver."],
      ["Credentials and backups", "RDB stores saved passwords in the system keychain or its encrypted file backend. JSON and CSV connection exports can include passwords in their URLs."],
      ["Multiple connections", "Keep several connections open. Choose which connection a query tab uses when you switch the sidebar."],
    ],
  },
  {
    id: "query-editor", title: "Query editor",
    image: editor, caption: "A saved query and its result set in the same tab.",
    items: [
      ["Writing queries", "Complete keywords and schema names, format supported statements, fold blocks, and find text in the editor."],
      ["Execution", "Run a selection, a statement, or a multi-statement SQL script. Use Explain to inspect a supported query plan."],
      ["Split panes", "Compare two editors with independent tabs and results. Organize tabs into groups and restore your workspace between sessions."],
      ["History and saved queries", "Save queries for reuse, reopen a previous query from history, and inspect executed statements in the SQL console."],
    ],
  },
  {
    id: "results", title: "Result grid and charts",
    image: chart, caption: "Choose label and value columns to plot a result set.",
    items: [
      ["Browse rows", "Page through a table, set the row limit, sort columns, and inspect the selected row in the details panel."],
      ["Columns and filters", "Resize, reorder, or hide columns. Search loaded rows or apply column filters when browsing a supported table."],
      ["Edit records", "Stage inserts, edits, and deletions where the driver supports them. Review pending changes before committing or discarding them."],
      ["Charts and clipboard", "Plot a numeric column against labels from the result set, or copy loaded rows as tab-separated text."],
    ],
  },
  {
    id: "schema", title: "Schema and database tools",
    image: grid, caption: "Schema objects, table data, and row details.",
    items: [
      ["Schema tree", "Switch databases and schemas, pin tables, inspect columns and indexes, and open function definitions where available."],
      ["Create objects", "On supported engines, create tables from column names, types, nullability, and primary keys."],
      ["Documents and keys", "Browse MongoDB collections, filter documents, and expand nested fields. Run Redis and Valkey commands to inspect keys."],
      ["Query languages", "Use SQL and its engine-specific dialects, Cassandra CQL, Redis commands, or mongosh-style queries."],
    ],
  },
  {
    id: "transfer", title: "Data import and export",
    items: [
      ["Import wizard", "Preview CSV or JSON data, map source fields to destination columns, and choose a target table. Supported SQL imports accept INSERT statements."],
      ["Result files", "Export displayed results as CSV, JSON, TSV, SQL inserts, or a Markdown table."],
      ["Connection exports", "Export saved connection profiles separately from result data. Treat the exported file as a credential backup."],
    ],
  },
  {
    id: "assistant", title: "In-app Assistant",
    image: assistant, caption: "Review the proposed SQL before approving a write.",
    items: [
      ["Ask", "Draft, explain, repair, optimize, or translate a query using schema and editor context. Ask leaves execution to you."],
      ["Agent", "Inspect metadata or request actual query results. Approve the exact SQL before a proposed write runs. Production connections block Agent writes."],
      ["Conversation settings", "Select a model, connection, and database for the conversation. Reuse prompt templates and include selected editor text."],
    ],
  },
  {
    id: "mcp", title: "MCP and terminal tools",
    image: mcp, caption: "Select database connections, client registrations, and write access in Settings.",
    items: [
      ["Desktop registration", "In Settings → MCP, select connections and agent clients. Review allowed databases per connection. Choose global registration or a project scope where supported."],
      ["Terminal manager", "Run rdb-cli mcp for the interactive registration wizard. The external client starts rdb-mcp over standard input and output."],
      ["Scoped tools", "Clients can list allowed connections, describe a schema, and execute queries within the configured scope. Write access starts off."],
    ],
  },
  {
    id: "preferences", title: "Navigation and preferences",
    image: palette, caption: "Search connections and workspace commands from the keyboard.",
    items: [
      ["Command palette", "Jump to a connection or schema object. Dock the sidebar on either side or collapse it to a rail."],
      ["Appearance", "Choose one of seven palettes or follow the system appearance. Adjust the editor font size and workspace zoom."],
      ["Editor defaults", "Set page size, query history length, table alias completion, and error highlighting."],
      ["Updates", "Check for releases in Settings and read What’s New. Direct installs support in-app updates. Package-managed installs show the upgrade command."],
    ],
  },
];
