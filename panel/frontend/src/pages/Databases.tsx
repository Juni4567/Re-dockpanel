import { useState, useEffect, useRef, useCallback, FormEvent, ChangeEvent, lazy, Suspense } from "react";
import { Link, useSearchParams } from "react-router-dom";
import { api, ApiError, withDesktopToken } from "../api";
import { formatBytes, formatDate } from "../utils/format";
import { useCopyToClipboard } from "../hooks/useCopyToClipboard";
import type { SiteSummary as Site } from "../types/site";
import { useAuth } from "../context/AuthContext";
import { isDesktopApp, deriveDbNameFromDomain, openExternalUrl } from "../utils/desktop";
import ConfirmDialog from "../components/ConfirmDialog";
import Modal from "../components/Modal";
import ProvisionLog from "../components/ProvisionLog";
import { MetricInfoTip } from "../components/FieldHelp";
import { showGlobalNotification } from "../context/NotificationContext";

const DatabaseMaintenanceTab = lazy(() => import("../components/DatabaseMaintenanceTab"));
const DatabaseCleanupModal = lazy(() => import("../components/DatabaseCleanupModal"));

// A Docker Stack a database can be provisioned against instead of a Site
// (GH #64: standalone DB provisioning for Docker Apps). Stacks are admin-only
// throughout the panel, so this list is only ever fetched/shown for admins.
interface Stack {
  id: string;
  name: string;
}

interface Database {
  id: string;
  site_id: string | null;
  stack_id: string | null;
  name: string;
  engine: string;
  db_user: string;
  container_id: string | null;
  port: number | null;
  created_at: string;
}

interface Credentials {
  host: string;
  port: number;
  database: string;
  username: string;
  password: string;
  engine: string;
  connection_string: string;
  internal_host: string;
}

interface QueryResult {
  columns: string[];
  rows: string[][];
  row_count: number;
  execution_time_ms: number;
  truncated: boolean;
}

const engineLabels: Record<string, string> = {
  postgres: "PostgreSQL 16",
  mysql: "MySQL 8.0",
  mariadb: "MariaDB 11",
  sqlite: "SQLite (Local)",
};

/* ─── Advanced Database Manager ───────────── */

type ManagerTab = "browse" | "structure" | "sql" | "import" | "export" | "find_replace" | "maintenance";

interface DumpFile {
  filename: string;
  size_bytes: number;
  created_at: string;
  unsupported?: string;
  import_blocked?: string;
}

interface SchemaOverview {
  tables?: QueryResult;
  foreign_keys?: QueryResult;
}

function AdvancedDatabaseManager({
  database,
  currentSiteDomain = "",
  initialTab = "browse",
  onClose,
  onDatabaseRenamed,
}: {
  database: Database;
  currentSiteDomain?: string;
  initialTab?: ManagerTab;
  onClose: () => void;
  onDatabaseRenamed?: (newDbId: string, newDbName: string) => void;
}) {
  const desktop = isDesktopApp();
  const { user } = useAuth();
  const isAdmin = user?.role === "admin";
  const canManageDiskDumps = desktop || isAdmin;
  const [activeTab, setActiveTab] = useState<ManagerTab>(
    (initialTab === "import" || initialTab === "export") && !canManageDiskDumps
      ? "browse"
      : initialTab
  );

  useEffect(() => {
    if (!canManageDiskDumps && (activeTab === "import" || activeTab === "export")) {
      setActiveTab("browse");
    }
  }, [canManageDiskDumps, activeTab]);
  const [tables, setTables] = useState<string[]>([]);
  const [tableDetails, setTableDetails] = useState<Record<string, { rows: string; sizeKb: string }>>({});
  const [foreignKeys, setForeignKeys] = useState<string[][]>([]);
  const [fkColumns, setFkColumns] = useState<string[]>([]);
  const [tablesLoading, setTablesLoading] = useState(true);
  const [selectedTable, setSelectedTable] = useState<string | null>(null);
  const [selectedTables, setSelectedTables] = useState<string[]>([]);
  const [tableSearch, setTableSearch] = useState("");

  const filteredTables = tables.filter((t) =>
    t.toLowerCase().includes(tableSearch.toLowerCase())
  );

  // Common quote char for identifiers: Postgres and SQLite use double-quotes, MySQL/MariaDB backticks
  const q = database.engine === "postgres" || database.engine === "sqlite" ? '"' : "`";

  // Lethal action confirmations
  const [confirmModal, setConfirmModal] = useState<{
    title: string;
    label: string;
    consequences: string[];
    confirmLabel?: string;
    onConfirm: () => void;
  } | null>(null);

  // Load tables & schema overview
  const loadTables = useCallback(async () => {
    setTablesLoading(true);
    try {
      const overview = await api.get<SchemaOverview>(`/databases/${database.id}/schema-overview`);
      if (overview.tables?.rows) {
        const tNames: string[] = [];
        const details: Record<string, { rows: string; sizeKb: string }> = {};
        for (const r of overview.tables.rows) {
          tNames.push(r[0]);
          details[r[0]] = { rows: r[2] || "0", sizeKb: r[3] || "0" };
        }
        setTables(tNames);
        setTableDetails(details);
        if (tNames.length > 0 && !selectedTable) {
          setSelectedTable(tNames[0]);
        }
      } else {
        const res = await api.get<QueryResult>(`/databases/${database.id}/tables`);
        const tNames = res.rows.map((r) => r[0]);
        setTables(tNames);
        if (tNames.length > 0 && !selectedTable) {
          setSelectedTable(tNames[0]);
        }
      }
      if (overview.foreign_keys?.rows) {
        setForeignKeys(overview.foreign_keys.rows);
        setFkColumns(overview.foreign_keys.columns || []);
      }
    } catch {
      try {
        const res = await api.get<QueryResult>(`/databases/${database.id}/tables`);
        const tNames = res.rows.map((r) => r[0]);
        setTables(tNames);
        if (tNames.length > 0 && !selectedTable) setSelectedTable(tNames[0]);
      } catch {
        // Ignored
      }
    } finally {
      setTablesLoading(false);
    }
  }, [database.id, selectedTable]);

  useEffect(() => {
    loadTables();
  }, [loadTables]);

  /* ──────────────── Browse Data Tab State ──────────────── */
  const [browseRows, setBrowseRows] = useState<QueryResult | null>(null);
  const [browseLoading, setBrowseLoading] = useState(false);
  const [browseError, setBrowseError] = useState("");
  const [browsePage, setBrowsePage] = useState(0);
  const [pageSize, setPageSize] = useState(25);
  const [totalRows, setTotalRows] = useState<number | null>(null);
  const [sortCol, setSortCol] = useState<string | null>(null);
  const [sortDir, setSortDir] = useState<"ASC" | "DESC">("ASC");
  const [whereClause, setWhereClause] = useState("");
  const [showInsertModal, setShowInsertModal] = useState(false);
  const [insertColValues, setInsertColValues] = useState<Record<string, string>>({});
  const [inserting, setInserting] = useState(false);

  // Inline cell editing (double-click to edit)
  const [editingCell, setEditingCell] = useState<{
    rIdx: number;
    cIdx: number;
    val: string;
    originalVal: string;
  } | null>(null);
  const [savingCell, setSavingCell] = useState(false);
  const [editingRowModal, setEditingRowModal] = useState<{
    rIdx: number;
    values: Record<string, string>;
    originalRow: string[];
  } | null>(null);
  const [savingRowModal, setSavingRowModal] = useState(false);

  // Desktop 1-click Adminer launcher + JSON/serialized cell inspector + Saved SQL snippets
  const [openingAdminer, setOpeningAdminer] = useState(false);
  const [inspectCellModal, setInspectCellModal] = useState<{ column: string; raw: string; prettyJson: string | null } | null>(null);
  const [savedSnippets, setSavedSnippets] = useState<{ id: string; label: string; sql: string }[]>(() => {
    try {
      const raw = localStorage.getItem("dp-saved-sql-snippets");
      const parsed = raw ? JSON.parse(raw) : [];
      return Array.isArray(parsed) ? parsed : [];
    } catch {
      return [];
    }
  });
  const [snippetLabel, setSnippetLabel] = useState("");

  const persistSnippets = (next: { id: string; label: string; sql: string }[]) => {
    setSavedSnippets(next);
    try {
      localStorage.setItem("dp-saved-sql-snippets", JSON.stringify(next));
    } catch {
      // Ignore storage quota errors
    }
  };

  const handleOpenAdminer = async () => {
    setOpeningAdminer(true);
    try {
      const res = await api.post<{ ok: boolean; url: string }>(`/databases/${database.id}/adminer-session`, {});
      if (res.url) {
        openExternalUrl(res.url);
        showGlobalNotification("success", `Opened ${database.name} in Adminer`);
      }
    } catch (err) {
      showGlobalNotification("error", err instanceof Error ? err.message : "Failed launching Adminer");
    } finally {
      setOpeningAdminer(false);
    }
  };

  const openCellInspector = (column: string, raw: string) => {
    let prettyJson: string | null = null;
    const trimmed = raw.trim();
    if ((trimmed.startsWith("{") && trimmed.endsWith("}")) || (trimmed.startsWith("[") && trimmed.endsWith("]"))) {
      try {
        prettyJson = JSON.stringify(JSON.parse(trimmed), null, 2);
      } catch {
        prettyJson = null;
      }
    }
    setInspectCellModal({ column, raw, prettyJson });
  };

  const buildRowWhereClause = useCallback(
    (columns: string[], row: string[]) => {
      const idColIdx = columns.findIndex(
        (c) => c.toLowerCase() === "id" || c.toLowerCase().endsWith("_id")
      );
      if (idColIdx !== -1 && row[idColIdx] !== "\\N" && row[idColIdx] !== "") {
        return [`${q}${columns[idColIdx]}${q} = '${row[idColIdx].replace(/'/g, "''")}'`];
      }
      return columns.map((c, idx) => {
        const v = row[idx];
        if (v === "\\N" || v === undefined) {
          return `${q}${c}${q} IS NULL`;
        }
        return `${q}${c}${q} = '${v.replace(/'/g, "''")}'`;
      });
    },
    [q]
  );

  const handleSaveCell = async () => {
    if (!editingCell || !browseRows || !selectedTable) return;
    const { rIdx, cIdx, val, originalVal } = editingCell;
    if (val === originalVal) {
      setEditingCell(null);
      return;
    }

    setSavingCell(true);
    try {
      const col = browseRows.columns[cIdx];
      const row = browseRows.rows[rIdx];
      const isNull = val === "\\N" || val.toUpperCase() === "NULL";

      const whereConditions = buildRowWhereClause(browseRows.columns, row);
      const escapedVal = val.replace(/'/g, "''");
      const setClause = isNull ? `${q}${col}${q} = NULL` : `${q}${col}${q} = '${escapedVal}'`;
      const limitClause = database.engine === "postgres" || database.engine === "sqlite" ? "" : " LIMIT 1";
      const sql = `UPDATE ${q}${selectedTable}${q} SET ${setClause} WHERE ${whereConditions.join(" AND ")}${limitClause}`;

      await api.post(`/databases/${database.id}/query`, { sql });

      const newRows = [...browseRows.rows];
      newRows[rIdx] = [...newRows[rIdx]];
      newRows[rIdx][cIdx] = isNull ? "\\N" : val;
      setBrowseRows({ ...browseRows, rows: newRows });

      showGlobalNotification("success", `Updated column "${col}" successfully`);
      setEditingCell(null);
    } catch (err) {
      showGlobalNotification(
        "error",
        err instanceof Error ? err.message : "Failed to update cell"
      );
    } finally {
      setSavingCell(false);
    }
  };

  const handleSaveRowModal = async () => {
    if (!editingRowModal || !browseRows || !selectedTable) return;
    setSavingRowModal(true);
    try {
      const setParts: string[] = [];
      browseRows.columns.forEach((col, idx) => {
        const newVal = editingRowModal.values[col] ?? "";
        const origRaw = editingRowModal.originalRow[idx];
        const origVal = origRaw === "\\N" ? "NULL" : origRaw;
        if (newVal !== origVal) {
          if (newVal === "\\N" || newVal.toUpperCase() === "NULL") {
            setParts.push(`${q}${col}${q} = NULL`);
          } else {
            setParts.push(`${q}${col}${q} = '${newVal.replace(/'/g, "''")}'`);
          }
        }
      });
      if (setParts.length === 0) {
        setEditingRowModal(null);
        return;
      }
      const whereConditions = buildRowWhereClause(browseRows.columns, editingRowModal.originalRow);
      const limitClause = database.engine === "postgres" || database.engine === "sqlite" ? "" : " LIMIT 1";
      const sql = `UPDATE ${q}${selectedTable}${q} SET ${setParts.join(", ")} WHERE ${whereConditions.join(" AND ")}${limitClause}`;
      await api.post(`/databases/${database.id}/query`, { sql });
      showGlobalNotification("success", "Row updated successfully");
      setEditingRowModal(null);
      loadBrowseData();
    } catch (err) {
      showGlobalNotification("error", err instanceof Error ? err.message : "Failed to update row");
    } finally {
      setSavingRowModal(false);
    }
  };

  const handleDeleteRow = async (rIdx: number) => {
    if (!browseRows || !selectedTable) return;
    const row = browseRows.rows[rIdx];
    const whereConditions = buildRowWhereClause(browseRows.columns, row);
    const limitClause = database.engine === "postgres" || database.engine === "sqlite" ? "" : " LIMIT 1";
    try {
      const sql = `DELETE FROM ${q}${selectedTable}${q} WHERE ${whereConditions.join(" AND ")}${limitClause}`;
      await api.post(`/databases/${database.id}/query`, { sql });
      showGlobalNotification("success", "Row deleted successfully");
      loadBrowseData();
      loadTables();
    } catch (err) {
      showGlobalNotification("error", err instanceof Error ? err.message : "Failed to delete row");
    }
  };

  const loadBrowseData = useCallback(async (tableToLoad?: string) => {
    const tbl = tableToLoad || selectedTable;
    if (!tbl) return;
    setBrowseLoading(true);
    setBrowseError("");
    try {
      let query = `SELECT * FROM ${q}${tbl}${q}`;
      if (whereClause.trim()) {
        query += ` WHERE ${whereClause.trim()}`;
      }
      if (sortCol) {
        query += ` ORDER BY ${q}${sortCol}${q} ${sortDir}`;
      }
      query += ` LIMIT ${pageSize} OFFSET ${browsePage * pageSize}`;

      const res = await api.post<QueryResult>(`/databases/${database.id}/query`, { sql: query });
      setBrowseRows(res);

      try {
        const countSql = `SELECT COUNT(*) FROM ${q}${tbl}${q}${whereClause.trim() ? ` WHERE ${whereClause.trim()}` : ""}`;
        const countRes = await api.post<QueryResult>(`/databases/${database.id}/query`, { sql: countSql });
        if (countRes.rows?.[0]?.[0]) {
          setTotalRows(parseInt(countRes.rows[0][0], 10));
        }
      } catch {
        // Non-fatal
      }
    } catch (e) {
      setBrowseError(e instanceof Error ? e.message : "Failed to load table data");
    } finally {
      setBrowseLoading(false);
    }
  }, [database.id, selectedTable, q, whereClause, sortCol, sortDir, pageSize, browsePage]);

  useEffect(() => {
    if (activeTab === "browse" && selectedTable) {
      loadBrowseData();
    }
  }, [activeTab, selectedTable, browsePage, pageSize, sortCol, sortDir, loadBrowseData]);

  const handleSort = (col: string) => {
    if (sortCol === col) {
      setSortDir((d) => (d === "ASC" ? "DESC" : "ASC"));
    } else {
      setSortCol(col);
      setSortDir("ASC");
    }
    setBrowsePage(0);
  };

  const handleTruncateTable = (tbl: string) => {
    setConfirmModal({
      title: `Empty (Truncate) Table: ${tbl}`,
      label: `Are you sure you want to erase all data in table "${tbl}"?`,
      consequences: [
        `All rows and data inside table "${tbl}" will be immediately deleted`,
        "Auto-increment primary keys will be reset to 1",
        "This action cannot be undone unless you have a recent database backup",
      ],
      confirmLabel: "Empty Table (Truncate)",
      onConfirm: async () => {
        try {
          const sql =
            database.engine === "postgres"
              ? `TRUNCATE TABLE ${q}${tbl}${q} CASCADE`
              : database.engine === "sqlite"
                ? `DELETE FROM ${q}${tbl}${q}`
                : `TRUNCATE TABLE ${q}${tbl}${q}`;
          await api.post(`/databases/${database.id}/query`, { sql });
          showGlobalNotification("success", `Table "${tbl}" emptied successfully`);
          loadBrowseData();
          loadTables();
        } catch (e) {
          showGlobalNotification("error", e instanceof Error ? e.message : "Truncate failed");
        } finally {
          setConfirmModal(null);
        }
      },
    });
  };

  const handleDropTable = (tbl: string) => {
    setConfirmModal({
      title: `Drop Table: ${tbl}`,
      label: `Are you sure you want to permanently DROP table "${tbl}"?`,
      consequences: [
        `The table definition and ALL data in "${tbl}" will be permanently destroyed`,
        "All associated column indexes, constraints, and triggers will be dropped",
        "Any application code or database foreign keys referencing this table will immediately fail",
      ],
      confirmLabel: "Permanently Drop Table",
      onConfirm: async () => {
        try {
          const sql = database.engine === "postgres" ? `DROP TABLE ${q}${tbl}${q} CASCADE` : `DROP TABLE ${q}${tbl}${q}`;
          await api.post(`/databases/${database.id}/query`, { sql });
          showGlobalNotification("success", `Table "${tbl}" dropped successfully`);
          setSelectedTable(null);
          loadTables();
        } catch (e) {
          showGlobalNotification("error", e instanceof Error ? e.message : "Drop table failed");
        } finally {
          setConfirmModal(null);
        }
      },
    });
  };

  const handleBulkDropTables = () => {
    if (selectedTables.length === 0) return;
    const count = selectedTables.length;
    const tablePreview = selectedTables.slice(0, 8).join(", ") + (count > 8 ? ` and ${count - 8} more` : "");
    setConfirmModal({
      title: `Drop ${count} Tables?`,
      label: `Are you sure you want to permanently DROP ${count} selected tables from "${database.name}"?`,
      consequences: [
        `Permanently deletes the following ${count} tables: ${tablePreview}`,
        "All table definitions, stored rows, schemas, column indexes, and constraints will be completely erased",
        "Any applications, APIs, or foreign key constraints referencing these tables will immediately fail",
        "This action is completely IRREVERSIBLE without a recent database backup",
      ],
      confirmLabel: `Permanently Drop ${count} Tables`,
      onConfirm: async () => {
        try {
          const tableList = selectedTables.map((t) => `${q}${t}${q}`).join(", ");
          const sql = database.engine === "postgres"
            ? `DROP TABLE IF EXISTS ${tableList} CASCADE`
            : `DROP TABLE IF EXISTS ${tableList}`;
          await api.post(`/databases/${database.id}/query`, { sql });
          showGlobalNotification("success", `Successfully dropped ${count} tables`);
          if (selectedTable && selectedTables.includes(selectedTable)) {
            setSelectedTable(null);
          }
          setSelectedTables([]);
          await loadTables();
        } catch (e) {
          showGlobalNotification("error", e instanceof Error ? e.message : "Drop tables failed");
        } finally {
          setConfirmModal(null);
        }
      },
    });
  };

  const handleBulkTruncateTables = () => {
    if (selectedTables.length === 0) return;
    const count = selectedTables.length;
    const tablePreview = selectedTables.slice(0, 8).join(", ") + (count > 8 ? ` and ${count - 8} more` : "");
    setConfirmModal({
      title: `Truncate ${count} Tables?`,
      label: `Are you sure you want to empty (truncate) ${count} selected tables?`,
      consequences: [
        `Erases ALL data rows inside the following ${count} tables: ${tablePreview}`,
        "Auto-increment primary keys will be reset to 1",
        "Cannot be undone unless you have a recent database backup",
      ],
      confirmLabel: `Truncate ${count} Tables`,
      onConfirm: async () => {
        try {
          if (database.engine === "postgres") {
            const tableList = selectedTables.map((t) => `${q}${t}${q}`).join(", ");
            await api.post(`/databases/${database.id}/query`, { sql: `TRUNCATE TABLE ${tableList} CASCADE` });
          } else if (database.engine === "sqlite") {
            for (const t of selectedTables) {
              await api.post(`/databases/${database.id}/query`, { sql: `DELETE FROM ${q}${t}${q}` });
            }
          } else {
            for (const t of selectedTables) {
              await api.post(`/databases/${database.id}/query`, { sql: `TRUNCATE TABLE ${q}${t}${q}` });
            }
          }
          showGlobalNotification("success", `Successfully truncated ${count} tables`);
          loadBrowseData();
          await loadTables();
          setSelectedTables([]);
        } catch (e) {
          showGlobalNotification("error", e instanceof Error ? e.message : "Truncate tables failed");
        } finally {
          setConfirmModal(null);
        }
      },
    });
  };

  const handleInsertRow = async () => {
    if (!selectedTable) return;
    const cols = Object.keys(insertColValues).filter((k) => insertColValues[k] !== "");
    if (cols.length === 0) {
      showGlobalNotification("error", "Please provide at least one column value");
      return;
    }
    setInserting(true);
    try {
      const colList = cols.map((c) => `${q}${c}${q}`).join(", ");
      const valList = cols.map((c) => {
        const v = insertColValues[c];
        return `'${v.replace(/'/g, "''")}'`;
      }).join(", ");
      const sql = `INSERT INTO ${q}${selectedTable}${q} (${colList}) VALUES (${valList})`;
      await api.post(`/databases/${database.id}/query`, { sql });
      showGlobalNotification("success", "Row inserted successfully");
      setShowInsertModal(false);
      setInsertColValues({});
      loadBrowseData();
      loadTables();
    } catch (e) {
      showGlobalNotification("error", e instanceof Error ? e.message : "Insert failed");
    } finally {
      setInserting(false);
    }
  };

  /* ──────────────── Structure Tab State ──────────────── */
  const [structureCols, setStructureCols] = useState<QueryResult | null>(null);
  const [structureIndexes, setStructureIndexes] = useState<QueryResult | null>(null);
  const [structureLoading, setStructureLoading] = useState(false);
  const [structureError, setStructureError] = useState("");
  const [showAddColumnModal, setShowAddColumnModal] = useState(false);
  const [newColName, setNewColName] = useState("");
  const [newColType, setNewColType] = useState("VARCHAR(255)");
  const [newColNullable, setNewColNullable] = useState(true);
  const [newColDefault, setNewColDefault] = useState("");
  const [showCreateTableModal, setShowCreateTableModal] = useState(false);
  const [newTableName, setNewTableName] = useState("");

  const loadStructure = useCallback(async () => {
    if (!selectedTable) return;
    setStructureLoading(true);
    setStructureError("");
    try {
      const [cols, idxs] = await Promise.allSettled([
        api.get<QueryResult>(`/databases/${database.id}/tables/${encodeURIComponent(selectedTable)}`),
        api.get<QueryResult>(`/databases/${database.id}/indexes/${encodeURIComponent(selectedTable)}`),
      ]);
      if (cols.status === "fulfilled") setStructureCols(cols.value);
      if (idxs.status === "fulfilled") setStructureIndexes(idxs.value);
    } catch (e) {
      setStructureError(e instanceof Error ? e.message : "Failed to load structure");
    } finally {
      setStructureLoading(false);
    }
  }, [database.id, selectedTable]);

  useEffect(() => {
    if (activeTab === "structure" && selectedTable) {
      loadStructure();
    }
  }, [activeTab, selectedTable, loadStructure]);

  const handleAddColumn = async (e: FormEvent) => {
    e.preventDefault();
    if (!selectedTable || !newColName.trim()) return;
    try {
      let sql = `ALTER TABLE ${q}${selectedTable}${q} ADD COLUMN ${q}${newColName.trim()}${q} ${newColType}`;
      if (!newColNullable) sql += " NOT NULL";
      if (newColDefault.trim()) sql += ` DEFAULT '${newColDefault.trim().replace(/'/g, "''")}'`;
      await api.post(`/databases/${database.id}/query`, { sql });
      showGlobalNotification("success", `Column "${newColName}" added successfully`);
      setShowAddColumnModal(false);
      setNewColName("");
      setNewColDefault("");
      loadStructure();
    } catch (err) {
      showGlobalNotification("error", err instanceof Error ? err.message : "Failed to add column");
    }
  };

  const handleDropColumn = (colName: string) => {
    if (!selectedTable) return;
    setConfirmModal({
      title: `Drop Column: ${colName}`,
      label: `Are you sure you want to drop column "${colName}" from table "${selectedTable}"?`,
      consequences: [
        `All data in column "${colName}" across all rows will be permanently erased`,
        "Any queries or software depending on this column will fail",
      ],
      confirmLabel: "Drop Column",
      onConfirm: async () => {
        try {
          const sql = `ALTER TABLE ${q}${selectedTable}${q} DROP COLUMN ${q}${colName}${q}`;
          await api.post(`/databases/${database.id}/query`, { sql });
          showGlobalNotification("success", `Column "${colName}" dropped successfully`);
          loadStructure();
        } catch (err) {
          showGlobalNotification("error", err instanceof Error ? err.message : "Failed to drop column");
        } finally {
          setConfirmModal(null);
        }
      },
    });
  };

  const handleCreateTable = async (e: FormEvent) => {
    e.preventDefault();
    if (!newTableName.trim()) return;
    try {
      const sql =
        database.engine === "postgres"
          ? `CREATE TABLE ${q}${newTableName.trim()}${q} (${q}id${q} SERIAL PRIMARY KEY, ${q}created_at${q} TIMESTAMP DEFAULT CURRENT_TIMESTAMP)`
          : database.engine === "sqlite"
            ? `CREATE TABLE ${q}${newTableName.trim()}${q} (${q}id${q} INTEGER PRIMARY KEY AUTOINCREMENT, ${q}created_at${q} DATETIME DEFAULT CURRENT_TIMESTAMP)`
            : `CREATE TABLE ${q}${newTableName.trim()}${q} (${q}id${q} INT AUTO_INCREMENT PRIMARY KEY, ${q}created_at${q} TIMESTAMP DEFAULT CURRENT_TIMESTAMP) ENGINE=InnoDB DEFAULT CHARSET=utf8mb4`;
      await api.post(`/databases/${database.id}/query`, { sql });
      showGlobalNotification("success", `Table "${newTableName}" created successfully`);
      setShowCreateTableModal(false);
      const createdName = newTableName.trim();
      setNewTableName("");
      await loadTables();
      setSelectedTable(createdName);
    } catch (err) {
      showGlobalNotification("error", err instanceof Error ? err.message : "Failed to create table");
    }
  };

  /* ──────────────── SQL Console Tab State ──────────────── */
  const [sqlQuery, setSqlQuery] = useState("");
  const [sqlResult, setSqlResult] = useState<QueryResult | null>(null);
  const [sqlLoading, setSqlLoading] = useState(false);
  const [sqlError, setSqlError] = useState("");
  const [sqlHistory, setSqlHistory] = useState<string[]>([]);
  const [sqlHistoryIdx, setSqlHistoryIdx] = useState(-1);
  const sqlEditorRef = useRef<HTMLTextAreaElement>(null);

  const executeSqlQuery = useCallback(
    async (rawSql?: string) => {
      const toRun = rawSql || sqlQuery;
      if (!toRun.trim()) return;
      setSqlLoading(true);
      setSqlError("");
      setSqlResult(null);
      try {
        const res = await api.post<QueryResult>(`/databases/${database.id}/query`, { sql: toRun });
        setSqlResult(res);
        setSqlHistory((prev) => [toRun, ...prev.filter((h) => h !== toRun)].slice(0, 50));
        setSqlHistoryIdx(-1);
      } catch (e) {
        setSqlError(e instanceof Error ? e.message : "Query execution failed");
      } finally {
        setSqlLoading(false);
      }
    },
    [database.id, sqlQuery]
  );

  const handleSqlKeyDown = (e: React.KeyboardEvent) => {
    if ((e.ctrlKey || e.metaKey) && e.key === "Enter") {
      e.preventDefault();
      executeSqlQuery();
    }
    if (e.ctrlKey && e.key === "ArrowUp" && sqlHistory.length > 0) {
      e.preventDefault();
      const next = Math.min(sqlHistoryIdx + 1, sqlHistory.length - 1);
      setSqlHistoryIdx(next);
      setSqlQuery(sqlHistory[next]);
    }
    if (e.ctrlKey && e.key === "ArrowDown" && sqlHistoryIdx > 0) {
      e.preventDefault();
      const next = sqlHistoryIdx - 1;
      setSqlHistoryIdx(next);
      setSqlQuery(sqlHistory[next]);
    }
  };

  /* ──────────────── Import & Upload Tab State ──────────────── */
  const [dumps, setDumps] = useState<DumpFile[]>([]);
  const [dumpsLoading, setDumpsLoading] = useState(false);
  const [dumpsError, setDumpsError] = useState("");
  const [importingDump, setImportingDump] = useState<string | null>(null);
  const [uploadProgress, setUploadProgress] = useState<number | null>(null);
  const [uploadStatus, setUploadStatus] = useState("");
  const [autoImportUpload, setAutoImportUpload] = useState(true);
  const [importSourceDomain, setImportSourceDomain] = useState(currentSiteDomain);
  const [importTargetDomain, setImportTargetDomain] = useState("");
  const [importRenameDb, setImportRenameDb] = useState(false);
  const [importNewDbName, setImportNewDbName] = useState("");
  const [importDbNameEdited, setImportDbNameEdited] = useState(false);
  const fileInputRef = useRef<HTMLInputElement>(null);

  const handleImportTargetDomainChange = (val: string) => {
    setImportTargetDomain(val);
    if (!importDbNameEdited) {
      const derived = deriveDbNameFromDomain(database.name, val);
      setImportNewDbName(derived);
      if (derived && val.trim() && val.trim().toLowerCase() !== importSourceDomain.trim().toLowerCase()) {
        setImportRenameDb(true);
      }
    }
  };

  const loadDumps = useCallback(async () => {
    if (!desktop && !isAdmin) {
      setDumps([]);
      setDumpsError("");
      return;
    }
    setDumpsLoading(true);
    setDumpsError("");
    try {
      const list = await api.get<DumpFile[]>(`/databases/${database.id}/dumps`);
      setDumps(Array.isArray(list) ? list : []);
    } catch (e) {
      setDumpsError(e instanceof Error ? e.message : "Failed to load dumps");
    } finally {
      setDumpsLoading(false);
    }
  }, [database.id, desktop, isAdmin]);

  useEffect(() => {
    if ((desktop || isAdmin) && (activeTab === "import" || activeTab === "export")) {
      loadDumps();
    }
  }, [activeTab, desktop, isAdmin, loadDumps]);

  const handleUploadDumpFile = async (e: ChangeEvent<HTMLInputElement>) => {
    const file = e.target.files?.[0];
    if (!file) return;

    if (!file.name.endsWith(".sql") && !file.name.endsWith(".sql.gz") && !file.name.endsWith(".gz") && !file.name.endsWith(".zip")) {
      showGlobalNotification("error", "Please select a valid .sql, .sql.gz, or .zip dump file");
      return;
    }

    setUploadProgress(10);
    setUploadStatus(`Reading ${file.name} (${formatBytes(file.size)})...`);

    const reader = new FileReader();
    reader.onprogress = (evt) => {
      if (evt.lengthComputable) {
        const pct = Math.round((evt.loaded / evt.total) * 40) + 10;
        setUploadProgress(pct);
      }
    };

    reader.onload = async () => {
      setUploadProgress(50);
      setUploadStatus("Encoding and uploading dump to server...");
      try {
        const resultStr = reader.result as string;
        const base64Index = resultStr.indexOf("base64,");
        const base64Content = base64Index !== -1 ? resultStr.substring(base64Index + 7) : resultStr;

        setUploadProgress(70);
        setUploadStatus(autoImportUpload ? "Uploading and restoring into database container..." : "Saving dump on server...");

        const uploadPayload: Record<string, unknown> = {
          filename: file.name,
          content: base64Content,
          auto_import: autoImportUpload,
        };
        if (importSourceDomain.trim()) uploadPayload.source_domain = importSourceDomain.trim();
        if (importTargetDomain.trim()) uploadPayload.target_domain = importTargetDomain.trim();
        if (importRenameDb) {
          uploadPayload.rename_db = true;
          if (importNewDbName.trim()) uploadPayload.new_db_name = importNewDbName.trim();
        }

        let uploadRes: { ok?: boolean; filename?: string; db_name?: string; new_db_id?: string } | undefined;
        try {
          uploadRes = await api.post(`/databases/${database.id}/upload-dump`, uploadPayload);
        } catch (err) {
          const body = err instanceof ApiError ? (err.body as any) : null;
          if (body?.requires_compat_confirm && Array.isArray(body?.compat_fixes)) {
            setConfirmModal({
              title: "SQL Compatibility Confirmation Required",
              label:
                (body.error as string) ||
                "This SQL dump contains syntax or collations incompatible with the target database.",
              consequences: [
                ...(body.compat_fixes as string[]),
                "Your original local .sql file is untouched — DockPanel only normalizes the staged copy sent to the database.",
              ],
              confirmLabel: "Apply Fixes & Import",
              onConfirm: async () => {
                setConfirmModal(null);
                setUploadProgress(75);
                setUploadStatus("Applying compatibility fixes and restoring database...");
                try {
                  const retryRes = await api.post<{ db_name?: string; new_db_id?: string }>(`/databases/${database.id}/upload-dump`, {
                    ...uploadPayload,
                    apply_compat_fixes: true,
                  });
                  setUploadProgress(100);
                  setUploadStatus("Finished!");
                  showGlobalNotification(
                    "success",
                    `Applied compatibility fixes and restored "${file.name}" into ${retryRes?.db_name || database.name}!`
                  );
                  if (retryRes?.new_db_id && retryRes.new_db_id !== database.id && retryRes.db_name) {
                    onDatabaseRenamed?.(retryRes.new_db_id, retryRes.db_name);
                  } else {
                    loadDumps();
                    loadTables();
                  }
                } catch (retryErr) {
                  const msg = retryErr instanceof Error ? retryErr.message : "Compat import failed";
                  showGlobalNotification("error", msg);
                } finally {
                  setUploadProgress(null);
                  setUploadStatus("");
                }
              },
            });
            setUploadProgress(null);
            setUploadStatus("");
            return;
          }
          throw err;
        }

        setUploadProgress(100);
        setUploadStatus("Finished!");
        showGlobalNotification(
          "success",
          autoImportUpload
            ? `Successfully uploaded and restored "${file.name}" into ${uploadRes?.db_name || database.name}!`
            : `Dump "${file.name}" uploaded successfully!`
        );
        if (uploadRes?.new_db_id && uploadRes.new_db_id !== database.id && uploadRes.db_name) {
          onDatabaseRenamed?.(uploadRes.new_db_id, uploadRes.db_name);
        } else {
          loadDumps();
          loadTables();
        }
      } catch (err) {
        const msg = err instanceof ApiError ? err.message : err instanceof Error ? err.message : "Upload failed";
        showGlobalNotification("error", msg);
      } finally {
        setTimeout(() => {
          setUploadProgress(null);
          setUploadStatus("");
          if (fileInputRef.current) fileInputRef.current.value = "";
        }, 2000);
      }
    };

    reader.onerror = () => {
      showGlobalNotification("error", "Failed to read file from disk");
      setUploadProgress(null);
      setUploadStatus("");
    };

    reader.readAsDataURL(file);
  };

  const handleImportDump = (filename: string) => {
    const hasDomainRewrite =
      importSourceDomain.trim() &&
      importTargetDomain.trim() &&
      importSourceDomain.trim().toLowerCase() !== importTargetDomain.trim().toLowerCase();
    const targetDbLabel = importRenameDb && importNewDbName.trim() ? importNewDbName.trim() : database.name;
    const consequences = [
      `All existing tables and records in "${database.name}" will be completely replaced by the dump`,
      ...(hasDomainRewrite
        ? [`Domain references will be rewritten from "${importSourceDomain.trim()}" to "${importTargetDomain.trim()}"`]
        : []),
      ...(importRenameDb && targetDbLabel !== database.name
        ? [`Database will be renamed from "${database.name}" to "${targetDbLabel}"`]
        : []),
      "Any uncommitted or recent changes since the backup was made will be permanently lost",
      "The database container will be temporarily locked while the dump is being imported",
    ];

    setConfirmModal({
      title: `Restore Database: ${database.name}`,
      label: `Are you sure you want to restore dump "${filename}" into "${targetDbLabel}"?`,
      consequences,
      confirmLabel: "Restore Database",
      onConfirm: async () => {
        setImportingDump(filename);
        try {
          const payload: Record<string, unknown> = { filename };
          if (importSourceDomain.trim()) payload.source_domain = importSourceDomain.trim();
          if (importTargetDomain.trim()) payload.target_domain = importTargetDomain.trim();
          if (importRenameDb) {
            payload.rename_db = true;
            if (importNewDbName.trim()) payload.new_db_name = importNewDbName.trim();
          }
          const res = await api.post<{ ok?: boolean; db_name?: string; new_db_id?: string }>(
            `/databases/${database.id}/import`,
            payload
          );
          showGlobalNotification(
            "success",
            `Dump "${filename}" restored into ${res?.db_name || targetDbLabel} successfully`
          );
          if (res?.new_db_id && res.new_db_id !== database.id && res.db_name) {
            onDatabaseRenamed?.(res.new_db_id, res.db_name);
          } else {
            loadTables();
            loadBrowseData();
          }
        } catch (e) {
          if (e instanceof ApiError && (e.status === 504 || e.status === 524)) {
            showGlobalNotification(
              "warn",
              "Import is still running on the server — it was NOT cancelled. Wait a moment and refresh before retrying.",
              "Import Still Running"
            );
          } else {
            const msg = e instanceof ApiError ? e.message : e instanceof Error ? e.message : "Import failed";
            showGlobalNotification("error", msg);
          }
        } finally {
          setImportingDump(null);
          setConfirmModal(null);
        }
      },
    });
  };

  const [deletingDump, setDeletingDump] = useState<string | null>(null);

  const handleDeleteDump = (filename: string) => {
    setConfirmModal({
      title: `Delete Dump File: ${filename}`,
      label: `Are you sure you want to delete backup dump "${filename}"?`,
      consequences: [
        `File "${filename}" will be permanently removed from disk on the server`,
        "This file will no longer be available for 1-click restore or download",
      ],
      confirmLabel: "Delete File",
      onConfirm: async () => {
        setDeletingDump(filename);
        try {
          await api.delete(`/databases/${database.id}/dumps/${encodeURIComponent(filename)}`);
          showGlobalNotification("success", `Dump "${filename}" deleted successfully`);
          loadDumps();
        } catch (e) {
          showGlobalNotification("error", e instanceof Error ? e.message : "Failed to delete dump");
        } finally {
          setDeletingDump(null);
          setConfirmModal(null);
        }
      },
    });
  };

  /* ──────────────── Export Tab State ──────────────── */
  const [exporting, setExporting] = useState(false);
  const [exportSourceDomain, setExportSourceDomain] = useState(currentSiteDomain);
  const [exportTargetDomain, setExportTargetDomain] = useState("");
  const [exportRenameDb, setExportRenameDb] = useState(false);
  const [exportNewDbName, setExportNewDbName] = useState("");
  const [exportDbNameEdited, setExportDbNameEdited] = useState(false);
  const [exportTargetServer, setExportTargetServer] = useState("native");

  const handleExportTargetDomainChange = (val: string) => {
    setExportTargetDomain(val);
    if (!exportDbNameEdited) {
      const derived = deriveDbNameFromDomain(database.name, val);
      setExportNewDbName(derived);
      if (derived && val.trim() && val.trim().toLowerCase() !== exportSourceDomain.trim().toLowerCase()) {
        setExportRenameDb(true);
      }
    }
  };

  const handleCreateExport = async () => {
    setExporting(true);
    try {
      const payload: Record<string, unknown> = {};
      if (exportSourceDomain.trim()) payload.source_domain = exportSourceDomain.trim();
      if (exportTargetDomain.trim()) payload.target_domain = exportTargetDomain.trim();
      if (exportRenameDb) {
        payload.rename_db = true;
        if (exportNewDbName.trim()) payload.new_db_name = exportNewDbName.trim();
      }
      if (exportTargetServer && exportTargetServer !== "native") {
        payload.target_server = exportTargetServer;
      }
      const res = await api.post<{ ok: boolean; filename: string; replacements?: number }>(
        `/databases/${database.id}/export`,
        payload
      );
      const extra =
        typeof res.replacements === "number" && res.replacements > 0
          ? ` (${res.replacements} domain reference${res.replacements === 1 ? "" : "s"} updated)`
          : "";
      showGlobalNotification("success", `Export "${res.filename}" generated successfully!${extra}`);
      loadDumps();
    } catch (e) {
      showGlobalNotification("error", e instanceof Error ? e.message : "Export failed");
    } finally {
      setExporting(false);
    }
  };

  /* ──────────────── Find & Replace Tab State ──────────────── */
  const [findTable, setFindTable] = useState<string>("");
  const [findColumn, setFindColumn] = useState<string>("");
  const [findText, setFindText] = useState("");
  const [replaceText, setReplaceText] = useState("");
  const [findColumnsList, setFindColumnsList] = useState<string[]>([]);
  const [previewMatchesCount, setPreviewMatchesCount] = useState<number | null>(null);
  const [findLoading, setFindLoading] = useState(false);

  useEffect(() => {
    if (findTable) {
      (async () => {
        try {
          const res = await api.get<QueryResult>(`/databases/${database.id}/tables/${encodeURIComponent(findTable)}`);
          if (res.rows) {
            setFindColumnsList(res.rows.map((r) => r[0]));
            if (res.rows.length > 0) setFindColumn(res.rows[0][0]);
          }
        } catch {
          // Ignored
        }
      })();
    }
  }, [database.id, findTable]);

  useEffect(() => {
    if (tables.length > 0 && !findTable) {
      setFindTable(tables[0]);
    }
  }, [tables, findTable]);

  const handlePreviewFind = async () => {
    if (!findTable || !findColumn || !findText) return;
    setFindLoading(true);
    setPreviewMatchesCount(null);
    try {
      const sql = `SELECT COUNT(*) FROM ${q}${findTable}${q} WHERE ${q}${findColumn}${q} LIKE '%${findText.replace(/'/g, "''")}%'`;
      const res = await api.post<QueryResult>(`/databases/${database.id}/query`, { sql });
      if (res.rows?.[0]?.[0]) {
        setPreviewMatchesCount(parseInt(res.rows[0][0], 10));
      }
    } catch (e) {
      showGlobalNotification("error", e instanceof Error ? e.message : "Preview count failed");
    } finally {
      setFindLoading(false);
    }
  };

  const handleExecuteReplace = () => {
    if (!findTable || !findColumn || !findText) return;
    setConfirmModal({
      title: `Find & Replace in Table: ${findTable}`,
      label: `Replace all occurrences of "${findText}" with "${replaceText}" in column "${findColumn}"?`,
      consequences: [
        `Directly modifies all matching rows in column "${findColumn}" of table "${findTable}"`,
        "This update cannot be undone automatically — ensure you have an export if needed",
      ],
      confirmLabel: "Execute Replace",
      onConfirm: async () => {
        setFindLoading(true);
        try {
          const sql = `UPDATE ${q}${findTable}${q} SET ${q}${findColumn}${q} = REPLACE(${q}${findColumn}${q}, '${findText.replace(/'/g, "''")}', '${replaceText.replace(/'/g, "''")}') WHERE ${q}${findColumn}${q} LIKE '%${findText.replace(/'/g, "''")}%'`;
          await api.post(`/databases/${database.id}/query`, { sql });
          showGlobalNotification("success", "Find & Replace completed successfully");
          setPreviewMatchesCount(null);
          loadBrowseData();
        } catch (e) {
          showGlobalNotification("error", e instanceof Error ? e.message : "Replace failed");
        } finally {
          setFindLoading(false);
          setConfirmModal(null);
        }
      },
    });
  };

  return (
    <div className="animate-fade-up">
      {/* Lethal Confirmation Dialog */}
      {confirmModal && (
        <ConfirmDialog
          title={confirmModal.title}
          label={confirmModal.label}
          consequences={confirmModal.consequences}
          confirmLabel={confirmModal.confirmLabel || "Confirm"}
          tone="danger"
          onConfirm={confirmModal.onConfirm}
          onCancel={() => setConfirmModal(null)}
        />
      )}

      {/* JSON / Serialized Cell Value Inspector */}
      {inspectCellModal && (
        <Modal
          isOpen={true}
          title={`Inspect Value — ${inspectCellModal.column}`}
          onClose={() => setInspectCellModal(null)}
        >
          <div className="space-y-3">
            <div className="flex items-center justify-between text-xs text-dark-400 font-mono">
              <span>{inspectCellModal.prettyJson ? "Formatted JSON" : "Raw / Serialized Value"}</span>
              <button
                type="button"
                onClick={() => {
                  navigator.clipboard?.writeText(inspectCellModal.prettyJson ?? inspectCellModal.raw);
                  showGlobalNotification("success", "Value copied to clipboard");
                }}
                className="px-2.5 py-1 rounded bg-dark-700 hover:bg-dark-600 text-dark-100"
              >
                Copy
              </button>
            </div>
            <pre className="p-3 rounded-lg bg-dark-950 border border-dark-700 text-xs font-mono text-dark-100 max-h-96 overflow-auto whitespace-pre-wrap break-all">
              {inspectCellModal.prettyJson ?? inspectCellModal.raw}
            </pre>
          </div>
        </Modal>
      )}

      {/* Top Header Bar */}
      <div className="flex flex-wrap items-center justify-between gap-4 mb-5 pb-4 border-b border-dark-600">
        <div className="flex items-center gap-3">
          <button
            onClick={onClose}
            className="px-3 py-1.5 text-sm text-dark-300 border border-dark-600 rounded-lg hover:text-dark-100 hover:border-dark-400 transition-colors"
          >
            &larr; Back to Databases
          </button>
          <div>
            <div className="flex items-center gap-2">
              <h1 className="text-base font-semibold text-dark-50 font-mono">{database.name}</h1>
              <span className="px-2 py-0.5 bg-dark-700 text-dark-200 rounded text-xs font-medium">
                {engineLabels[database.engine] || database.engine}
              </span>
              {database.site_id && currentSiteDomain && (
                <Link
                  to={`/sites/${database.site_id}`}
                  className="px-2 py-0.5 bg-rust-500/10 text-rust-400 hover:bg-rust-500/20 rounded text-xs font-mono transition-colors"
                  title="Open linked site"
                >
                  {currentSiteDomain}
                </Link>
              )}
              {database.port && (
                <span className="text-xs text-dark-400 font-mono">Port {database.port}</span>
              )}
              {isDesktopApp() && (
                <button
                  type="button"
                  disabled={openingAdminer}
                  onClick={handleOpenAdminer}
                  className="px-2.5 py-0.5 rounded text-xs font-medium bg-accent-500/15 text-accent-300 border border-accent-500/30 hover:bg-accent-500/25 disabled:opacity-50 transition-colors"
                  title="Launch single-file Adminer in your browser with automatic one-time login"
                >
                  {openingAdminer ? "Opening Adminer..." : "Open in Adminer ↗"}
                </button>
              )}
            </div>
            <p className="text-xs text-dark-400 mt-0.5">Built-in SQL Management Studio & Browser</p>
          </div>
        </div>

        {/* Tab Navigation */}
        <div className="flex flex-wrap items-center gap-1 bg-dark-800 p-1 rounded-lg border border-dark-600">
          {[
            { id: "browse", label: "Browse Data", icon: "M3.375 19.5h17.25m-17.25 0a1.125 1.125 0 0 1-1.125-1.125M3.375 19.5h7.5c.621 0 1.125-.504 1.125-1.125m-9.75 0V5.625m0 12.75v-1.5c0-.621.504-1.125 1.125-1.125m18.375 2.625V5.625m0 12.75c0 .621-.504 1.125-1.125 1.125m1.125-1.125v-1.5c0-.621-.504-1.125-1.125-1.125m0 3.75h-7.5A1.125 1.125 0 0 1 12 18.375m9.75-12.75c0-.621-.504-1.125-1.125-1.125H3.375c-.621 0-1.125.504-1.125 1.125m19.5 0v1.5c0 .621-.504 1.125-1.125 1.125M2.25 5.625v1.5c0 .621.504 1.125 1.125 1.125m0 0h17.25m-17.25 0h7.5c.621 0 1.125.504 1.125 1.125M3.375 8.25c-.621 0-1.125.504-1.125 1.125v1.5c0 .621.504 1.125 1.125 1.125m17.25-3.75h-7.5c-.621 0-1.125.504-1.125 1.125m8.625-1.125c.621 0 1.125.504 1.125 1.125v1.5c0 .621-.504 1.125-1.125 1.125m-17.25 0h17.25m-17.25 0h7.5c.621 0 1.125.504 1.125 1.125M3.375 12c-.621 0-1.125.504-1.125 1.125v1.5c0 .621.504 1.125 1.125 1.125m17.25-3.75h-7.5c-.621 0-1.125.504-1.125 1.125m8.625-1.125c.621 0 1.125.504 1.125 1.125v1.5c0 .621-.504 1.125-1.125 1.125m-17.25 0h17.25" },
            { id: "structure", label: "Structure", icon: "M3.75 6A2.25 2.25 0 0 1 6 3.75h2.25A2.25 2.25 0 0 1 10.5 6v2.25a2.25 2.25 0 0 1-2.25 2.25H6a2.25 2.25 0 0 1-2.25-2.25V6ZM3.75 15.75A2.25 2.25 0 0 1 6 13.5h2.25a2.25 2.25 0 0 1 2.25 2.25V18a2.25 2.25 0 0 1-2.25 2.25H6A2.25 2.25 0 0 1 3.75 18v-2.25ZM13.5 6a2.25 2.25 0 0 1 2.25-2.25H18A2.25 2.25 0 0 1 20.25 6v2.25A2.25 2.25 0 0 1 18 10.5h-2.25a2.25 2.25 0 0 1-2.25-2.25V6ZM13.5 15.75a2.25 2.25 0 0 1 2.25-2.25H18a2.25 2.25 0 0 1 2.25 2.25V18A2.25 2.25 0 0 1 18 20.25h-2.25A2.25 2.25 0 0 1 13.5 18v-2.25Z" },
            { id: "sql", label: "SQL Console", icon: "M6.75 7.5l3 2.25-3 2.25m4.5 0h3m-9 8.25h13.5A2.25 2.25 0 0 0 21 18V6a2.25 2.25 0 0 0-2.25-2.25H5.25A2.25 2.25 0 0 0 3 6v12a2.25 2.25 0 0 0 2.25 2.25Z" },
            ...(canManageDiskDumps
              ? [
                  { id: "import", label: "Import & Upload", icon: "M3 16.5v2.25A2.25 2.25 0 0 0 5.25 21h13.5A2.25 2.25 0 0 0 21 18.5V16.5m-13.5-9L12 3m0 0l4.5 4.5M12 3v13.5" },
                  { id: "export", label: "Export & Backups", icon: "M3 16.5v2.25A2.25 2.25 0 0 0 5.25 21h13.5A2.25 2.25 0 0 0 21 18.5V16.5M16.5 12 12 16.5m0 0L7.5 12m4.5 4.5V3" },
                ]
              : []),
            { id: "find_replace", label: "Find & Replace", icon: "M21 21l-5.197-5.197m0 0A7.5 7.5 0 1 0 5.196 5.196a7.5 7.5 0 0 0 10.607 10.607ZM10.5 7.5v6m3-3h-6" },
            { id: "maintenance", label: "Optimize & Clean", icon: "M9.813 15.904 9 18.75l-.813-2.846a4.5 4.5 0 0 0-3.09-3.09L2.25 12l2.846-.813a4.5 4.5 0 0 0 3.09-3.09L9 5.25l.813 2.846a4.5 4.5 0 0 0 3.09 3.09L15.75 12l-2.846.813a4.5 4.5 0 0 0-3.09 3.09ZM18.259 8.715 18 9.75l-.259-1.035a3.375 3.375 0 0 0-2.455-2.456L14.25 6l1.036-.259a3.375 3.375 0 0 0 2.455-2.456L18 2.25l.259 1.035a3.375 3.375 0 0 0 2.456 2.456L21.75 6l-1.035.259a3.375 3.375 0 0 0-2.456 2.456Z" },
          ].map((t) => (
            <button
              key={t.id}
              onClick={() => setActiveTab(t.id as ManagerTab)}
              className={`flex items-center gap-1.5 px-3 py-1.5 rounded-md text-xs font-medium transition-colors ${
                activeTab === t.id
                  ? "bg-rust-500 text-white shadow-sm"
                  : "text-dark-300 hover:text-dark-100 hover:bg-dark-700/60"
              }`}
            >
              <svg className="w-3.5 h-3.5" fill="none" viewBox="0 0 24 24" stroke="currentColor" strokeWidth={1.8}>
                <path strokeLinecap="round" strokeLinejoin="round" d={t.icon} />
              </svg>
              {t.label}
            </button>
          ))}
        </div>
      </div>

      {/* Main Container */}
      <div className="flex flex-col lg:flex-row gap-4" style={{ minHeight: "calc(100vh - 240px)" }}>
        {/* Left Sidebar (Only for Browse & Structure) */}
        {(activeTab === "browse" || activeTab === "structure") && (
          <div className="w-full lg:w-64 shrink-0 max-h-72 lg:max-h-none bg-dark-800 rounded-lg border border-dark-600 overflow-hidden flex flex-col">
            <div className="px-3.5 py-3 border-b border-dark-600 space-y-2">
              <div className="flex items-center justify-between">
                <span className="text-xs font-semibold text-dark-300 uppercase font-mono tracking-wider">
                  Tables ({filteredTables.length}{tables.length !== filteredTables.length ? ` / ${tables.length}` : ""})
                </span>
                <div className="flex items-center gap-1.5">
                  <button
                    type="button"
                    onClick={() => setShowCreateTableModal(true)}
                    aria-label="Create new table"
                    className="p-1 rounded hover:bg-dark-700 text-rust-400 hover:text-rust-300 transition-colors"
                    title="Create new table"
                  >
                    <svg className="w-4 h-4" fill="none" viewBox="0 0 24 24" stroke="currentColor" strokeWidth={2} aria-hidden="true">
                      <path strokeLinecap="round" strokeLinejoin="round" d="M12 4.5v15m7.5-7.5h-15" />
                    </svg>
                  </button>
                  <button
                    type="button"
                    onClick={loadTables}
                    aria-label="Refresh tables"
                    className="p-1 rounded hover:bg-dark-700 text-dark-400 hover:text-dark-200 transition-colors"
                    title="Refresh tables"
                  >
                    <svg className="w-3.5 h-3.5" fill="none" viewBox="0 0 24 24" stroke="currentColor" strokeWidth={2} aria-hidden="true">
                      <path strokeLinecap="round" strokeLinejoin="round" d="M16.023 9.348h4.992v-.001M2.985 19.644v-4.992m0 0h4.992m-4.993 0 3.181 3.183a8.25 8.25 0 0 0 13.803-3.7M4.031 9.865a8.25 8.25 0 0 1 13.803-3.7l3.181 3.182" />
                    </svg>
                  </button>
                </div>
              </div>

              {/* Table search filter */}
              {tables.length > 5 && (
                <div className="relative">
                  <input
                    aria-label="Filter database tables"
                    type="text"
                    value={tableSearch}
                    onChange={(e) => setTableSearch(e.target.value)}
                    placeholder="Filter tables..."
                    className="w-full bg-dark-900 border border-dark-600 rounded px-2.5 py-1 text-xs font-mono text-dark-100 placeholder-dark-400 focus:outline-none focus:border-rust-500"
                  />
                  {tableSearch && (
                    <button
                      type="button"
                      aria-label="Clear table filter"
                      onClick={() => setTableSearch("")}
                      className="absolute right-2 top-1 text-dark-400 hover:text-dark-200 text-xs"
                    >
                      &times;
                    </button>
                  )}
                </div>
              )}

              {/* Select All Checkbox */}
              {filteredTables.length > 0 && (
                <div className="flex items-center justify-between pt-1 border-t border-dark-700/60 text-xs text-dark-400">
                  <label className="flex items-center gap-2 cursor-pointer select-none">
                    <input
                      type="checkbox"
                      checked={
                        filteredTables.length > 0 &&
                        filteredTables.every((t) => selectedTables.includes(t))
                      }
                      onChange={(e) => {
                        if (e.target.checked) {
                          const allFiltered = Array.from(new Set([...selectedTables, ...filteredTables]));
                          setSelectedTables(allFiltered);
                        } else {
                          setSelectedTables((prev) => prev.filter((t) => !filteredTables.includes(t)));
                        }
                      }}
                      className="rounded border-dark-600 text-rust-500 focus:ring-0 bg-dark-900 cursor-pointer"
                    />
                    <span className="text-[11px] font-mono">
                      {selectedTables.length > 0 ? `${selectedTables.length} selected` : "Select All"}
                    </span>
                  </label>
                  {selectedTables.length > 0 && (
                    <button
                      onClick={() => setSelectedTables([])}
                      className="text-[11px] text-dark-400 hover:text-dark-200"
                    >
                      Clear
                    </button>
                  )}
                </div>
              )}
            </div>

            <div className="overflow-y-auto flex-1 p-1 space-y-0.5">
              {tablesLoading ? (
                <div className="p-3 space-y-2">
                  {[...Array(6)].map((_, i) => (
                    <div key={i} className="h-6 bg-dark-700/60 rounded animate-pulse" />
                  ))}
                </div>
              ) : filteredTables.length === 0 ? (
                <div className="text-center py-8 text-xs text-dark-400">
                  {tables.length === 0 ? (
                    <>
                      No tables found.<br />
                      <button
                        onClick={() => setShowCreateTableModal(true)}
                        className="mt-2 text-rust-400 hover:underline"
                      >
                        + Create table
                      </button>
                    </>
                  ) : (
                    <>No tables matching &quot;{tableSearch}&quot;</>
                  )}
                </div>
              ) : (
                filteredTables.map((t) => {
                  const detail = tableDetails[t];
                  const isSelected = selectedTable === t;
                  const isChecked = selectedTables.includes(t);
                  return (
                    <div
                      key={t}
                      className={`group flex items-center gap-2 px-2 py-1.5 rounded text-xs font-mono transition-colors ${
                        isSelected
                          ? "bg-rust-500/15 text-rust-400 font-semibold border border-rust-500/30"
                          : "text-dark-200 hover:bg-dark-700 hover:text-dark-50"
                      }`}
                    >
                      <input
                        type="checkbox"
                        aria-label={`Select table ${t}`}
                        checked={isChecked}
                        onChange={(e) => {
                          e.stopPropagation();
                          if (e.target.checked) {
                            setSelectedTables((prev) => [...prev, t]);
                          } else {
                            setSelectedTables((prev) => prev.filter((item) => item !== t));
                          }
                        }}
                        className="rounded border-dark-600 text-rust-500 focus:ring-0 bg-dark-900 shrink-0 cursor-pointer"
                      />
                      <button
                        type="button"
                        onClick={() => {
                          setSelectedTable(t);
                          setBrowsePage(0);
                        }}
                        className="flex-1 min-w-0 text-left flex items-center justify-between"
                      >
                        <span className="truncate">{t}</span>
                        {detail && (
                          <span className="text-[10px] text-dark-400 font-mono shrink-0 ml-1.5">
                            {detail.rows}r
                          </span>
                        )}
                      </button>
                    </div>
                  );
                })
              )}
            </div>

            {/* Bulk Action Footer */}
            {selectedTables.length > 0 && (
              <div className="p-2.5 border-t border-dark-600 bg-dark-900/90 space-y-2">
                <div className="text-[11px] font-mono text-dark-200 font-semibold flex items-center justify-between">
                  <span>Selected: {selectedTables.length} table{selectedTables.length !== 1 ? "s" : ""}</span>
                  <button
                    onClick={() => setSelectedTables([])}
                    className="text-[10px] text-dark-400 hover:text-dark-200"
                  >
                    Deselect
                  </button>
                </div>
                <div className="grid grid-cols-2 gap-1.5">
                  <button
                    onClick={handleBulkTruncateTables}
                    className="px-2 py-1 text-[11px] rounded bg-warn-500/15 text-warn-400 hover:bg-warn-500/25 border border-warn-500/30 font-medium transition-colors"
                  >
                    Truncate
                  </button>
                  <button
                    onClick={handleBulkDropTables}
                    className="px-2 py-1 text-[11px] rounded bg-danger-500/20 text-danger-400 hover:bg-danger-500/30 border border-danger-500/40 font-medium transition-colors flex items-center justify-center gap-1"
                  >
                    <svg className="w-3 h-3" fill="none" viewBox="0 0 24 24" stroke="currentColor" strokeWidth={2}>
                      <path strokeLinecap="round" strokeLinejoin="round" d="M14.74 9l-.346 9m-4.788 0L9.26 9m9.968-3.21c.342.052.682.107 1.022.166m-1.022-.165L18.16 19.673a2.25 2.25 0 01-2.244 2.077H8.084a2.25 2.25 0 01-2.244-2.077L4.772 5.79m14.456 0a48.108 48.108 0 00-3.478-.397m-12 .562c.34-.059.68-.114 1.022-.165m0 0a48.11 48.11 0 013.478-.397m7.5 0v-.916c0-1.18-.91-2.164-2.09-2.201a51.964 51.964 0 00-3.32 0c-1.18.037-2.09 1.022-2.09 2.201v.916m7.5 0a48.667 48.667 0 00-7.5 0" />
                    </svg>
                    Drop ({selectedTables.length})
                  </button>
                </div>
              </div>
            )}
          </div>
        )}

        {/* Right Active Tab Content */}
        <div className="flex-1 min-w-0">
          {/* TAB 1: BROWSE DATA */}
          {activeTab === "browse" && (
            <div className="space-y-4">
              {selectedTable ? (
                <>
                  {/* Action & Filter Bar */}
                  <div className="bg-dark-800 rounded-lg border border-dark-600 p-3.5 flex flex-wrap items-center justify-between gap-3">
                    <div className="flex items-center gap-3">
                      <span className="text-sm font-semibold text-dark-100 font-mono">{selectedTable}</span>
                      {totalRows !== null && (
                        <span className="text-xs text-dark-400 font-mono">
                          ({totalRows.toLocaleString()} total rows)
                        </span>
                      )}
                    </div>

                    <div className="flex items-center gap-2">
                      <button
                        onClick={() => {
                          setInsertColValues({});
                          setShowInsertModal(true);
                        }}
                        className="px-2.5 py-1.5 bg-rust-500 text-white rounded text-xs font-medium hover:bg-rust-600 transition-colors flex items-center gap-1.5"
                      >
                        <svg className="w-3.5 h-3.5" fill="none" viewBox="0 0 24 24" stroke="currentColor" strokeWidth={2}>
                          <path strokeLinecap="round" strokeLinejoin="round" d="M12 4.5v15m7.5-7.5h-15" />
                        </svg>
                        Insert Row
                      </button>
                      <button
                        onClick={() => handleTruncateTable(selectedTable)}
                        className="px-2.5 py-1.5 bg-warn-500/10 text-warn-400 hover:bg-warn-500/20 border border-warn-500/20 rounded text-xs font-medium transition-colors"
                        title="Empty all rows"
                      >
                        Empty (Truncate)
                      </button>
                      <button
                        onClick={() => handleDropTable(selectedTable)}
                        className="px-2.5 py-1.5 bg-danger-500/10 text-danger-400 hover:bg-danger-500/20 border border-danger-500/20 rounded text-xs font-medium transition-colors"
                        title="Permanently drop table"
                      >
                        Drop Table
                      </button>
                    </div>
                  </div>

                  {/* Filter WHERE Query */}
                  <div className="bg-dark-800 rounded-lg border border-dark-600 p-3 flex flex-wrap items-center gap-2">
                    <span className="text-xs font-mono text-dark-400 uppercase font-semibold">WHERE</span>
                    <input
                      type="text"
                      value={whereClause}
                      onChange={(e) => setWhereClause(e.target.value)}
                      onKeyDown={(e) => {
                        if (e.key === "Enter") {
                          setBrowsePage(0);
                          loadBrowseData();
                        }
                      }}
                      placeholder="e.g. status = 'active' OR id > 100"
                      className="flex-1 min-w-[200px] bg-dark-900 border border-dark-600 rounded px-2.5 py-1 text-xs font-mono text-dark-100 placeholder-dark-400 focus:outline-none focus:border-dark-400"
                    />
                    <button
                      onClick={() => {
                        setBrowsePage(0);
                        loadBrowseData();
                      }}
                      className="px-3 py-1 bg-dark-700 hover:bg-dark-600 text-dark-100 rounded text-xs font-medium transition-colors"
                    >
                      Filter
                    </button>
                    {whereClause && (
                      <button
                        onClick={() => {
                          setWhereClause("");
                          setBrowsePage(0);
                        }}
                        className="px-2 py-1 text-dark-400 hover:text-dark-200 text-xs"
                      >
                        Clear
                      </button>
                    )}

                    <div className="h-4 w-px bg-dark-600 mx-1 hidden sm:block" />

                    {/* Page Size Selector */}
                    <div className="flex items-center gap-1.5 ml-auto text-xs text-dark-400 font-mono">
                      <span>Show:</span>
                      <select
                        value={pageSize}
                        onChange={(e) => {
                          setPageSize(Number(e.target.value));
                          setBrowsePage(0);
                        }}
                        className="bg-dark-900 border border-dark-600 rounded px-2 py-1 text-xs text-dark-200 focus:outline-none"
                      >
                        <option value={10}>10</option>
                        <option value={25}>25</option>
                        <option value={50}>50</option>
                        <option value={100}>100</option>
                      </select>
                    </div>
                  </div>

                  {/* Error banner */}
                  {browseError && (
                    <div className="bg-danger-500/10 text-danger-400 text-xs p-3 rounded-lg border border-danger-500/20">
                      {browseError}
                    </div>
                  )}

                  {/* Data Grid Table */}
                  <div className="bg-dark-800 rounded-lg border border-dark-600 overflow-x-auto">
                    {browseLoading ? (
                      <div className="p-8 text-center text-dark-400 text-xs flex items-center justify-center gap-2">
                        <span className="w-4 h-4 border-2 border-rust-500 border-t-transparent rounded-full animate-spin" />
                        Fetching table rows...
                      </div>
                    ) : !browseRows || browseRows.rows.length === 0 ? (
                      <div className="p-12 text-center text-dark-400 text-xs">
                        No rows found matching current query or table is empty.
                      </div>
                    ) : (
                      <div className="overflow-x-auto">
                      <table className="w-full text-left">
                        <thead>
                          <tr className="border-b border-dark-600 bg-dark-900/80 sticky top-0">
                              <th className="px-3 py-2 text-[10px] text-dark-400 uppercase font-mono w-10">#</th>
                              {browseRows.columns.map((col) => (
                                <th
                                  key={col}
                                  onClick={() => handleSort(col)}
                                  className="px-3 py-2 text-xs font-semibold text-dark-200 font-mono whitespace-nowrap cursor-pointer hover:text-rust-400 select-none"
                                >
                                  <div className="flex items-center gap-1">
                                    <span>{col}</span>
                                    {sortCol === col && (
                                      <span className="text-rust-400">{sortDir === "ASC" ? "▲" : "▼"}</span>
                                    )}
                                  </div>
                                </th>
                              ))}
                              <th className="px-3 py-2 text-[10px] text-dark-400 uppercase font-mono text-right">Actions</th>
                            </tr>
                          </thead>
                          <tbody className="divide-y divide-dark-700/60 font-mono text-xs">
                            {browseRows.rows.map((row, rIdx) => (
                              <tr key={rIdx} className="hover:bg-dark-700/30 transition-colors">
                                <td className="px-3 py-2 text-[10px] text-dark-400 font-mono">
                                  {browsePage * pageSize + rIdx + 1}
                                </td>
                                {row.map((val, cIdx) => {
                                  const isEditing = editingCell?.rIdx === rIdx && editingCell?.cIdx === cIdx;
                                  return (
                                    <td
                                      key={cIdx}
                                      onDoubleClick={() => {
                                        setEditingCell({
                                          rIdx,
                                          cIdx,
                                          val: val === "\\N" ? "" : val,
                                          originalVal: val === "\\N" ? "" : val,
                                        });
                                      }}
                                      className={`px-3 py-2 whitespace-nowrap max-w-sm truncate relative transition-colors ${
                                        isEditing
                                          ? "p-1 bg-dark-900 border border-rust-500 rounded"
                                          : "text-dark-200 cursor-pointer hover:bg-dark-700/50 hover:text-dark-50"
                                      }`}
                                      title={isEditing ? undefined : `Double-click to edit (current: ${val})`}
                                    >
                                      {isEditing ? (
                                        <div className="flex items-center gap-1 min-w-[160px]">
                                          <input
                                            autoFocus
                                            type="text"
                                            value={editingCell.val}
                                            onChange={(e) =>
                                              setEditingCell({ ...editingCell, val: e.target.value })
                                            }
                                            onKeyDown={(e) => {
                                              if (e.key === "Enter") handleSaveCell();
                                              if (e.key === "Escape") setEditingCell(null);
                                            }}
                                            disabled={savingCell}
                                            className="flex-1 bg-dark-950 border border-dark-600 rounded px-2 py-0.5 text-xs text-dark-50 focus:outline-none focus:border-rust-500 font-mono"
                                          />
                                          <button
                                            type="button"
                                            onClick={handleSaveCell}
                                            disabled={savingCell}
                                            className="p-1 text-rust-400 hover:text-rust-300 transition-colors"
                                            title="Save (Enter)"
                                          >
                                            ✓
                                          </button>
                                          <button aria-label="Cancel (Esc)"
                                            type="button"
                                            onClick={() => setEditingCell(null)}
                                            className="p-1 text-dark-400 hover:text-dark-200 transition-colors"
                                            title="Cancel (Esc)"
                                          >
                                            ✕
                                          </button>
                                        </div>
                                      ) : val === "\\N" ? (
                                        <span className="text-dark-400 italic text-[10px]">NULL</span>
                                      ) : val === "" ? (
                                        <span className="text-dark-400 italic text-[10px]">(empty)</span>
                                      ) : (
                                        <span className="inline-flex items-center gap-1.5 max-w-full">
                                          <span className="truncate">{val}</span>
                                          {(val.length > 80 ||
                                            val.trim().startsWith("{") ||
                                            val.trim().startsWith("[") ||
                                            val.trim().startsWith("a:") ||
                                            val.trim().startsWith("O:")) && (
                                            <button
                                              type="button"
                                              onClick={(e) => {
                                                e.stopPropagation();
                                                openCellInspector(browseRows.columns[cIdx], val);
                                              }}
                                              className="shrink-0 px-1 py-0.2 rounded bg-dark-700 hover:bg-dark-600 text-[10px] text-accent-300 font-mono"
                                              title="Inspect JSON / full value"
                                            >
                                              {val.trim().startsWith("{") || val.trim().startsWith("[") ? "{ }" : "⋯"}
                                            </button>
                                          )}
                                        </span>
                                      )}
                                    </td>
                                  );
                                })}
                                <td className="px-3 py-2 text-right whitespace-nowrap">
                                  <div className="inline-flex items-center gap-2">
                                    <button
                                      type="button"
                                      onClick={() => {
                                        const vals: Record<string, string> = {};
                                        browseRows.columns.forEach((col, ci) => {
                                          vals[col] = row[ci] === "\\N" ? "NULL" : (row[ci] ?? "");
                                        });
                                        setEditingRowModal({ rIdx, values: vals, originalRow: row });
                                      }}
                                      className="text-xs text-accent-400 hover:text-accent-300 font-sans"
                                    >
                                      Edit
                                    </button>
                                    <button
                                      type="button"
                                      onClick={() => handleDeleteRow(rIdx)}
                                      className="text-xs text-danger-400 hover:text-danger-300 font-sans"
                                    >
                                      Delete
                                    </button>
                                  </div>
                                </td>
                              </tr>
                            ))}
                          </tbody>
                      </table>
                      </div>
                    )}

                    {/* Pagination Bar */}
                    {browseRows && (
                      <div className="p-3 border-t border-dark-600 bg-dark-900/60 flex items-center justify-between text-xs text-dark-300 font-mono">
                        <div>
                          Showing {browseRows.rows.length} rows &middot; Page {browsePage + 1}
                          {browseRows.execution_time_ms ? ` (${browseRows.execution_time_ms}ms)` : ""}
                        </div>
                        <div className="flex items-center gap-2">
                          <button
                            onClick={() => setBrowsePage((p) => Math.max(0, p - 1))}
                            disabled={browsePage === 0 || browseLoading}
                            className="px-2.5 py-1 rounded bg-dark-700 text-dark-200 hover:bg-dark-600 disabled:opacity-40 transition-colors"
                          >
                            &larr; Prev
                          </button>
                          <button
                            onClick={() => setBrowsePage((p) => p + 1)}
                            disabled={browseRows.rows.length < pageSize || browseLoading}
                            className="px-2.5 py-1 rounded bg-dark-700 text-dark-200 hover:bg-dark-600 disabled:opacity-40 transition-colors"
                          >
                            Next &rarr;
                          </button>
                        </div>
                      </div>
                    )}
                  </div>
                </>
              ) : (
                <div className="bg-dark-800 rounded-lg border border-dark-600 p-12 text-center text-dark-400 text-sm">
                  Select a table from the sidebar to browse its rows and records.
                </div>
              )}
            </div>
          )}

          {/* TAB 2: STRUCTURE */}
          {activeTab === "structure" && (
            <div className="space-y-4">
              {selectedTable ? (
                <>
                  <div className="bg-dark-800 rounded-lg border border-dark-600 p-4 flex flex-wrap items-center justify-between gap-3">
                    <div>
                      <h2 className="text-sm font-semibold text-dark-100 font-mono">{selectedTable} Schema</h2>
                      <p className="text-xs text-dark-400 mt-0.5">Columns, indexes and relational foreign keys</p>
                    </div>
                    <div className="flex items-center gap-2">
                      <button
                        onClick={() => setShowAddColumnModal(true)}
                        className="px-3 py-1.5 bg-rust-500 text-white rounded text-xs font-medium hover:bg-rust-600 transition-colors flex items-center gap-1.5"
                      >
                        <svg className="w-3.5 h-3.5" fill="none" viewBox="0 0 24 24" stroke="currentColor" strokeWidth={2}>
                          <path strokeLinecap="round" strokeLinejoin="round" d="M12 4.5v15m7.5-7.5h-15" />
                        </svg>
                        Add Column
                      </button>
                      <button
                        onClick={loadStructure}
                        className="px-2.5 py-1.5 bg-dark-700 text-dark-200 hover:bg-dark-600 rounded text-xs font-medium transition-colors"
                      >
                        Refresh
                      </button>
                    </div>
                  </div>

                  {structureError && (
                    <div className="bg-danger-500/10 text-danger-400 text-xs p-3 rounded-lg border border-danger-500/20">
                      {structureError}
                    </div>
                  )}

                  {/* Columns Table */}
                  <div className="bg-dark-800 rounded-lg border border-dark-600 overflow-hidden">
                    <div className="px-4 py-2.5 border-b border-dark-600 bg-dark-900/60 flex items-center justify-between">
                      <span className="text-xs uppercase font-mono tracking-wider text-dark-300 font-semibold">
                        Columns ({structureCols?.rows?.length || 0})
                      </span>
                    </div>
                    {structureLoading ? (
                      <div className="p-5 space-y-2.5" aria-label="Loading column schema">
                        {[1, 2, 3, 4].map((i) => (
                          <div key={i} className="h-7 bg-dark-700/60 rounded animate-pulse" />
                        ))}
                      </div>
                    ) : !structureCols || structureCols.rows.length === 0 ? (
                      <div className="p-6 text-center text-xs text-dark-400">No columns found.</div>
                    ) : (
                      <div className="overflow-x-auto">
                      <table className="w-full text-left text-xs font-mono">
                        <thead>
                          <tr className="border-b border-dark-600 bg-dark-700/40 text-dark-300">
                            <th className="px-4 py-2 uppercase">Column</th>
                            <th className="px-4 py-2 uppercase">Type</th>
                            <th className="px-4 py-2 uppercase">Nullable</th>
                            <th className="px-4 py-2 uppercase">Default</th>
                            <th className="px-4 py-2 uppercase">Key</th>
                            <th className="px-4 py-2 uppercase text-right">Actions</th>
                          </tr>
                        </thead>
                        <tbody className="divide-y divide-dark-700/60">
                          {structureCols.rows.map((col, idx) => {
                            const colName = col[0];
                            const colType = col[1];
                            const isNull = database.engine === "postgres" ? col[3] : col[2];
                            const defVal = database.engine === "postgres" ? col[4] : col[3];
                            const keyVal = database.engine === "postgres" ? "" : col[4];
                            return (
                              <tr key={idx} className="hover:bg-dark-700/30 transition-colors">
                                <td className="px-4 py-2.5 font-semibold text-dark-100">{colName}</td>
                                <td className="px-4 py-2.5 text-rust-400">{colType}</td>
                                <td className="px-4 py-2.5 text-dark-300">{isNull === "YES" ? "Yes" : "No"}</td>
                                <td className="px-4 py-2.5 text-dark-400">{defVal || "-"}</td>
                                <td className="px-4 py-2.5 text-accent-400">{keyVal || "-"}</td>
                                <td className="px-4 py-2.5 text-right">
                                  <button
                                    onClick={() => handleDropColumn(colName)}
                                    className="text-danger-400 hover:text-danger-300 text-xs"
                                    title="Drop Column"
                                  >
                                    Drop
                                  </button>
                                </td>
                              </tr>
                            );
                          })}
                        </tbody>
                      </table>
                      </div>
                    )}
                  </div>

                  {/* Indexes Table */}
                  {structureIndexes && structureIndexes.rows.length > 0 && (
                    <div className="bg-dark-800 rounded-lg border border-dark-600 overflow-hidden">
                      <div className="px-4 py-2.5 border-b border-dark-600 bg-dark-900/60">
                        <span className="text-xs uppercase font-mono tracking-wider text-dark-300 font-semibold">
                          Indexes
                        </span>
                      </div>
                      <div className="overflow-x-auto">
                      <table className="w-full text-left text-xs font-mono">
                        <thead>
                          <tr className="border-b border-dark-600 bg-dark-700/40 text-dark-300">
                            {structureIndexes.columns.map((c, i) => (
                              <th key={i} className="px-4 py-2 uppercase">{c}</th>
                            ))}
                          </tr>
                        </thead>
                        <tbody className="divide-y divide-dark-700/60">
                          {structureIndexes.rows.map((row, i) => (
                            <tr key={i} className="hover:bg-dark-700/30">
                              {row.map((cell, j) => (
                                <td key={j} className="px-4 py-2 text-dark-200">{cell}</td>
                              ))}
                            </tr>
                          ))}
                        </tbody>
                      </table>
                      </div>
                    </div>
                  )}

                  {/* Foreign Keys / Relations */}
                  {(() => {
                    const srcTableIdx = fkColumns.indexOf("source_table");
                    const srcColIdx = fkColumns.indexOf("source_column");
                    const tgtTableIdx = fkColumns.indexOf("target_table");
                    const tgtColIdx = fkColumns.indexOf("target_column");
                    const related = foreignKeys.filter(
                      (fk) => fk[srcTableIdx] === selectedTable || fk[tgtTableIdx] === selectedTable
                    );
                    if (related.length === 0) return null;
                    return (
                      <div className="bg-dark-800 rounded-lg border border-dark-600 overflow-hidden">
                        <div className="px-4 py-2.5 border-b border-dark-600 bg-dark-900/60">
                          <span className="text-xs uppercase font-mono tracking-wider text-dark-300 font-semibold">
                            Foreign Key Relationships
                          </span>
                        </div>
                        <div className="p-4 space-y-2">
                          {related.map((fk, idx) => (
                            <div key={idx} className="flex items-center gap-2 text-xs font-mono">
                              <span className="text-dark-100 font-semibold">{fk[srcTableIdx]}</span>
                              <span className="text-dark-400">.</span>
                              <span className="text-rust-400">{fk[srcColIdx]}</span>
                              <span className="text-dark-400">&rarr;</span>
                              <span className="text-dark-100 font-semibold">{fk[tgtTableIdx]}</span>
                              <span className="text-dark-400">.</span>
                              <span className="text-rust-400">{fk[tgtColIdx]}</span>
                            </div>
                          ))}
                        </div>
                      </div>
                    );
                  })()}
                </>
              ) : (
                <div className="bg-dark-800 rounded-lg border border-dark-600 p-12 text-center text-dark-400 text-sm">
                  Select a table from the sidebar to inspect its structure.
                </div>
              )}
            </div>
          )}

          {/* TAB 3: SQL CONSOLE */}
          {activeTab === "sql" && (
            <div className="space-y-4">
              <div className="bg-dark-800 rounded-lg border border-dark-600 p-4 space-y-3">
                <div className="flex flex-wrap items-center justify-between gap-2">
                  <div className="flex items-center gap-2">
                    <span className="text-xs uppercase font-mono tracking-wider text-dark-300 font-semibold">
                      Query Editor
                    </span>
                    <span className="text-[10px] text-dark-400 font-mono">(Ctrl+Enter to Run)</span>
                  </div>

                  {/* Preset Query Snippets */}
                  <div className="flex flex-wrap items-center gap-1.5">
                    {[
                      { label: "SELECT *", qStr: selectedTable ? `SELECT * FROM ${q}${selectedTable}${q} LIMIT 50;` : `SELECT * FROM ... LIMIT 50;` },
                      { label: "SHOW TABLES", qStr: database.engine === "postgres" ? "SELECT tablename FROM pg_tables WHERE schemaname = 'public';" : "SHOW TABLES;" },
                      { label: "PROCESSLIST", qStr: database.engine === "postgres" ? "SELECT * FROM pg_stat_activity;" : "SHOW PROCESSLIST;" },
                      { label: "STATUS", qStr: database.engine === "postgres" ? "SELECT * FROM pg_stat_database;" : "SHOW TABLE STATUS;" },
                    ].map((snip, i) => (
                      <button
                        key={i}
                        type="button"
                        onClick={() => setSqlQuery(snip.qStr)}
                        className="px-2 py-0.5 rounded text-[11px] font-mono bg-dark-700 text-dark-300 hover:text-dark-100 hover:bg-dark-600 transition-colors"
                      >
                        {snip.label}
                      </button>
                    ))}
                  </div>
                </div>

                <textarea
                  ref={sqlEditorRef}
                  value={sqlQuery}
                  onChange={(e) => setSqlQuery(e.target.value)}
                  onKeyDown={handleSqlKeyDown}
                  className="w-full h-36 bg-dark-900 border border-dark-600 rounded-lg p-3 text-xs font-mono text-dark-100 resize-y focus:outline-none focus:border-rust-500 placeholder-dark-400"
                  placeholder="SELECT * FROM table WHERE ... ;"
                  spellCheck={false}
                />

                <div className="flex items-center justify-between">
                  <div className="flex items-center gap-2">
                    <button
                      onClick={() => executeSqlQuery()}
                      disabled={sqlLoading || !sqlQuery.trim()}
                      className="px-4 py-2 bg-rust-500 text-white rounded text-xs font-semibold hover:bg-rust-600 disabled:opacity-50 transition-colors flex items-center gap-2"
                    >
                      {sqlLoading && (
                        <span className="w-3.5 h-3.5 border-2 border-white/30 border-t-white rounded-full animate-spin" />
                      )}
                      Execute Query
                    </button>
                    {sqlHistory.length > 0 && (
                      <span className="text-[10px] text-dark-400 font-mono hidden sm:inline">
                        Ctrl+Up/Down for history
                      </span>
                    )}
                  </div>

                  {sqlResult && (
                    <span className="text-xs text-dark-400 font-mono">
                      {sqlResult.execution_time_ms}ms &middot; {sqlResult.row_count} row{sqlResult.row_count !== 1 ? "s" : ""}
                    </span>
                  )}
                </div>

                {/* Saved SQL Snippets */}
                <div className="pt-2 border-t border-dark-700/70 flex flex-wrap items-center gap-2">
                  <input
                    type="text"
                    value={snippetLabel}
                    onChange={(e) => setSnippetLabel(e.target.value)}
                    placeholder="Save snippet name..."
                    className="w-44 bg-dark-900 border border-dark-600 rounded px-2 py-1 text-[11px] text-dark-100 placeholder-dark-400 focus:outline-none focus:border-rust-500"
                  />
                  <button
                    type="button"
                    disabled={!snippetLabel.trim() || !sqlQuery.trim()}
                    onClick={() => {
                      const next = [
                        ...savedSnippets,
                        { id: String(Date.now()), label: snippetLabel.trim(), sql: sqlQuery.trim() },
                      ].slice(-20);
                      persistSnippets(next);
                      setSnippetLabel("");
                    }}
                    className="px-2.5 py-1 rounded text-[11px] bg-dark-700 hover:bg-dark-600 text-dark-200 disabled:opacity-40"
                  >
                    Save Snippet
                  </button>
                  {savedSnippets.map((sn) => (
                    <span
                      key={sn.id}
                      className="inline-flex items-center gap-1 px-2 py-0.5 rounded bg-dark-700/80 border border-dark-600 text-[11px] font-mono text-dark-200"
                    >
                      <button
                        type="button"
                        onClick={() => setSqlQuery(sn.sql)}
                        className="hover:text-rust-300"
                        title={sn.sql}
                      >
                        {sn.label}
                      </button>
                      <button
                        type="button"
                        aria-label={`Remove snippet ${sn.label}`}
                        onClick={() => persistSnippets(savedSnippets.filter((x) => x.id !== sn.id))}
                        className="text-dark-400 hover:text-danger-400"
                      >
                        &times;
                      </button>
                    </span>
                  ))}
                </div>
              </div>

              {/* Error Output */}
              {sqlError && (
                <div className="bg-danger-500/10 text-danger-400 text-xs p-4 rounded-lg border border-danger-500/20 font-mono whitespace-pre-wrap">
                  {sqlError}
                </div>
              )}

              {/* Results Table */}
              {sqlResult && sqlResult.columns.length > 0 && (
                <div className="bg-dark-800 rounded-lg border border-dark-600 overflow-x-auto">
                  <table className="w-full text-left font-mono text-xs">
                    <thead>
                      <tr className="border-b border-dark-600 bg-dark-900/80 sticky top-0">
                        <th className="px-3 py-2 text-[10px] text-dark-400 w-10">#</th>
                        {sqlResult.columns.map((c, i) => (
                          <th key={i} className="px-3 py-2 text-dark-200 font-semibold whitespace-nowrap">
                            {c}
                          </th>
                        ))}
                      </tr>
                    </thead>
                    <tbody className="divide-y divide-dark-700/60">
                      {sqlResult.rows.map((row, rIdx) => (
                        <tr key={rIdx} className="hover:bg-dark-700/30">
                          <td className="px-3 py-1.5 text-[10px] text-dark-400">{rIdx + 1}</td>
                          {row.map((cell, cIdx) => (
                            <td key={cIdx} className="px-3 py-1.5 text-dark-200 whitespace-nowrap max-w-sm truncate" title={cell}>
                              {cell === "" || cell === "\N" ? (
                                <span className="text-dark-400 italic text-[10px]">NULL</span>
                              ) : (
                                cell
                              )}
                            </td>
                          ))}
                        </tr>
                      ))}
                    </tbody>
                  </table>
                </div>
              )}

              {/* DDL/DML Success */}
              {sqlResult && sqlResult.columns.length === 0 && !sqlError && (
                <div className="bg-dark-800 rounded-lg border border-dark-600 p-8 text-center text-xs text-dark-300 font-mono">
                  Query executed successfully in {sqlResult.execution_time_ms}ms (0 rows returned).
                </div>
              )}
            </div>
          )}

          {/* TAB 4: IMPORT & UPLOAD */}
          {activeTab === "import" && canManageDiskDumps && (
            <div className="space-y-5">
              {/* Direct Browser Upload Zone */}
              <div className="bg-dark-800 rounded-lg border border-dashed border-dark-500 p-6 text-center hover:border-rust-500 transition-colors">
                <input
                  ref={fileInputRef}
                  type="file"
                  accept=".sql,.sql.gz,.gz,.zip"
                  onChange={handleUploadDumpFile}
                  className="hidden"
                  id="db-dump-file-picker"
                />
                <label htmlFor="db-dump-file-picker" className="cursor-pointer block">
                  <div className="w-12 h-12 mx-auto rounded-full bg-rust-500/10 text-rust-400 flex items-center justify-center mb-3">
                    <svg className="w-6 h-6" fill="none" viewBox="0 0 24 24" stroke="currentColor" strokeWidth={2}>
                      <path strokeLinecap="round" strokeLinejoin="round" d="M3 16.5v2.25A2.25 2.25 0 0 0 5.25 21h13.5A2.25 2.25 0 0 0 21 18.5V16.5m-13.5-9L12 3m0 0l4.5 4.5M12 3v13.5" />
                    </svg>
                  </div>
                  <h3 className="text-sm font-semibold text-dark-100">Upload Database Dump (.sql or .sql.gz)</h3>
                  <p className="text-xs text-dark-400 mt-1 max-w-md mx-auto">
                    Select a dump file directly from your computer. No need to SSH or SCP into server folders!
                  </p>
                </label>

                {/* Auto Import Checkbox */}
                <div className="mt-4 flex items-center justify-center gap-2">
                  <input
                    type="checkbox"
                    id="auto-import-check"
                    checked={autoImportUpload}
                    onChange={(e) => setAutoImportUpload(e.target.checked)}
                    className="rounded border-dark-600 text-rust-500 focus:ring-0 bg-dark-900"
                  />
                  <label htmlFor="auto-import-check" className="text-xs text-dark-200 cursor-pointer">
                    Automatically restore into database immediately after upload
                  </label>
                </div>

                {/* Live Upload Progress */}
                {uploadProgress !== null && (
                  <div className="mt-5 max-w-md mx-auto space-y-2">
                    <div className="flex justify-between text-xs font-mono text-dark-300">
                      <span>{uploadStatus}</span>
                      <span>{uploadProgress}%</span>
                    </div>
                    <div className="w-full bg-dark-900 rounded-full h-2 overflow-hidden border border-dark-600">
                      <div
                        className="bg-rust-500 h-2 rounded-full transition-all duration-300"
                        style={{ width: `${uploadProgress}%` }}
                      />
                    </div>
                  </div>
                )}
              </div>

              {/* Domain & Database Rename Options for Import / Restore */}
              <div className="bg-dark-800 rounded-lg border border-dark-600 p-4 space-y-3">
                <div>
                  <h4 className="text-xs font-semibold uppercase font-mono tracking-wider text-dark-200">
                    Domain Rewrite &amp; Database Rename (Optional)
                  </h4>
                  <p className="text-[11px] text-dark-400 mt-0.5">
                    Change domain references from the current one to anything during import/restore, and optionally rename the database to match.
                  </p>
                </div>
                <div className="grid grid-cols-1 md:grid-cols-2 gap-3">
                  <div>
                    <label htmlFor="dp-databases-1" className="block text-[11px] font-medium text-dark-300 mb-1">Current Domain (in dump)</label>
                    <input id="dp-databases-1"
                      type="text"
                      value={importSourceDomain}
                      onChange={(e) => setImportSourceDomain(e.target.value)}
                      placeholder="e.g. old-site.com"
                      className="w-full bg-dark-900 border border-dark-600 rounded px-3 py-1.5 text-xs font-mono text-dark-100 focus:outline-none focus:border-rust-500"
                    />
                  </div>
                  <div>
                    <label htmlFor="dp-databases-2" className="block text-[11px] font-medium text-dark-300 mb-1">New / Target Domain</label>
                    <input id="dp-databases-2"
                      type="text"
                      value={importTargetDomain}
                      onChange={(e) => handleImportTargetDomainChange(e.target.value)}
                      placeholder="e.g. new-site.test (leave blank to keep)"
                      className="w-full bg-dark-900 border border-dark-600 rounded px-3 py-1.5 text-xs font-mono text-dark-100 focus:outline-none focus:border-rust-500"
                    />
                  </div>
                </div>
                <div className="flex flex-wrap items-center gap-3 pt-1">
                  <label className="flex items-center gap-2 text-xs text-dark-200 cursor-pointer">
                    <input
                      type="checkbox"
                      checked={importRenameDb}
                      onChange={(e) => setImportRenameDb(e.target.checked)}
                      className="rounded border-dark-600 text-rust-500 focus:ring-0 bg-dark-900"
                    />
                    Rename database according to updated domain
                  </label>
                  {importRenameDb && (
                    <input
                      type="text"
                      value={importNewDbName}
                      onChange={(e) => {
                        setImportNewDbName(e.target.value);
                        setImportDbNameEdited(true);
                      }}
                      placeholder="New database name"
                      className="flex-1 min-w-[180px] bg-dark-900 border border-dark-600 rounded px-3 py-1.5 text-xs font-mono text-dark-100 focus:outline-none focus:border-rust-500"
                    />
                  )}
                </div>
              </div>

              {/* Available Server Dumps */}
              {(desktop || isAdmin) && (
              <div className="bg-dark-800 rounded-lg border border-dark-600 overflow-hidden">
                <div className="px-5 py-3.5 border-b border-dark-600 flex items-center justify-between">
                  <div>
                    <h3 className="text-xs font-semibold uppercase font-mono tracking-wider text-dark-300">
                      Available Server Backups & Dumps
                    </h3>
                    <p className="text-[11px] text-dark-400 mt-0.5">Stored in /var/backups/dockpanel/databases/{database.name}</p>
                  </div>
                  <button
                    onClick={loadDumps}
                    className="px-2.5 py-1 text-xs rounded bg-dark-700 text-dark-200 hover:bg-dark-600 transition-colors"
                  >
                    Refresh
                  </button>
                </div>

                {dumpsError && (
                  <div className="p-4 text-xs text-danger-400 bg-danger-500/10 border-b border-danger-500/20">
                    {dumpsError}
                  </div>
                )}

                {dumpsLoading ? (
                  <div className="p-5 space-y-2.5" aria-label="Loading dumps">
                    {[1, 2, 3].map((i) => (
                      <div key={i} className="h-12 bg-dark-700/60 rounded animate-pulse" />
                    ))}
                  </div>
                ) : !dumpsError && dumps.length === 0 ? (
                  <div className="p-10 text-center text-xs text-dark-400">
                    No dump files found for this database. Use the upload box above or create an export to generate one.
                  </div>
                ) : !dumpsError ? (
                  <div className="divide-y divide-dark-700/60 font-mono text-xs">
                    {dumps.map((d) => {
                      const blockedReason = d.unsupported || d.import_blocked;
                      return (
                      <div key={d.filename} className="p-4 flex flex-wrap items-center justify-between gap-3 hover:bg-dark-700/20">
                        <div className="min-w-0 flex-1">
                          <div className="flex flex-wrap items-center gap-2">
                            <span className={`font-semibold ${blockedReason ? "text-dark-300" : "text-dark-100"}`}>{d.filename}</span>
                            {blockedReason && (
                              <span className="inline-flex items-center px-2 py-0.5 rounded text-[11px] font-sans font-medium bg-dark-700 text-dark-300 border border-dark-600">
                                Not importable
                              </span>
                            )}
                          </div>
                          <div className="text-[11px] text-dark-400 mt-0.5">
                            {formatBytes(d.size_bytes)} &middot; {d.created_at}
                          </div>
                          {blockedReason && (
                            <p className="text-[11px] font-sans text-warn-400 mt-1">
                              {d.unsupported || d.import_blocked}
                            </p>
                          )}
                        </div>

                        <div className="flex items-center gap-2">
                          <button
                            onClick={() => {
                              window.open(
                                withDesktopToken(
                                  `/api/databases/${database.id}/dumps/${encodeURIComponent(d.filename)}/download`
                                ),
                                "_blank",
                                "noopener,noreferrer"
                              );
                            }}
                            className="px-2.5 py-1.5 rounded bg-dark-700 text-dark-200 hover:bg-dark-600 transition-colors text-xs font-sans font-medium"
                          >
                            Download
                          </button>
                          <button
                            onClick={() => handleImportDump(d.filename)}
                            disabled={importingDump === d.filename || Boolean(blockedReason)}
                            title={blockedReason || "Restore this dump into the database"}
                            className="px-3 py-1.5 rounded bg-rust-500 text-white hover:bg-rust-600 disabled:opacity-50 disabled:cursor-not-allowed transition-colors text-xs font-sans font-medium"
                          >
                            {importingDump === d.filename ? "Restoring..." : "Restore"}
                          </button>
                          <button aria-label="Delete dump from disk"
                            onClick={() => handleDeleteDump(d.filename)}
                            disabled={deletingDump === d.filename}
                            className="p-1.5 rounded text-dark-400 hover:text-danger-400 hover:bg-danger-500/10 transition-colors"
                            title="Delete dump from disk"
                          >
                            <svg className="w-4 h-4" fill="none" viewBox="0 0 24 24" stroke="currentColor" strokeWidth={2}>
                              <path strokeLinecap="round" strokeLinejoin="round" d="m14.74 9-.346 9m-4.788 0L9.26 9m9.968-3.21c.342.052.682.107 1.022.166m-1.022-.165L18.16 19.673a2.25 2.25 0 0 1-2.244 2.077H8.084a2.25 2.25 0 0 1-2.244-2.077L4.772 5.79m14.456 0a48.108 48.108 0 0 0-3.478-.397m-12 .562c.34-.059.68-.114 1.022-.165m0 0a48.11 48.11 0 0 1 3.478-.397m7.5 0v-.916c0-1.18-.91-2.164-2.09-2.201a51.964 51.964 0 0 0-3.32 0c-1.18.037-2.09 1.022-2.09 2.201v.916m7.5 0a48.667 48.667 0 0 0-7.5 0" />
                            </svg>
                          </button>
                        </div>
                      </div>
                      );
                    })}
                  </div>
                ) : null}
              </div>
              )}
            </div>
          )}

          {/* TAB 5: EXPORT & BACKUPS */}
          {activeTab === "export" && canManageDiskDumps && (
            <div className="space-y-5">
              <div className="bg-dark-800 rounded-lg border border-dark-600 p-5 space-y-4">
                <div className="flex flex-wrap items-center justify-between gap-4">
                  <div>
                    <h3 className="text-sm font-semibold text-dark-100 font-mono">Create Fresh Database Dump</h3>
                    <p className="text-xs text-dark-400 mt-1 max-w-xl">
                      Executes a live dump and packages it ready for 1-click download. Optionally rewrite domain URLs and rename the exported database.
                    </p>
                  </div>
                  <button
                    onClick={handleCreateExport}
                    disabled={exporting}
                    className="px-4 py-2 bg-rust-500 text-white rounded-lg text-xs font-semibold hover:bg-rust-600 disabled:opacity-50 transition-colors flex items-center gap-2"
                  >
                    {exporting && (
                      <span className="w-3.5 h-3.5 border-2 border-white/30 border-t-white rounded-full animate-spin" />
                    )}
                    {exporting ? "Generating Export..." : "Create Fresh Export (.sql.gz)"}
                  </button>
                </div>

                <div className="border-t border-dark-700 pt-4 space-y-3">
                  <div className="grid grid-cols-1 md:grid-cols-3 gap-3">
                    <div>
                      <label htmlFor="dp-databases-3" className="block text-[11px] font-medium text-dark-300 mb-1">Target DB Server / Compatibility</label>
                      <select id="dp-databases-3"
                        value={exportTargetServer}
                        onChange={(e) => setExportTargetServer(e.target.value)}
                        className="w-full bg-dark-900 border border-dark-600 rounded px-3 py-1.5 text-xs font-mono text-dark-100 focus:outline-none focus:border-rust-500"
                      >
                        <option value="native">Native (Current Server)</option>
                        <option value="mysql55">MySQL 5.5 (e.g. 5.5.68)</option>
                        <option value="mysql57">MySQL 5.6 / 5.7</option>
                        <option value="mysql80">MySQL 8.0</option>
                        <option value="mariadb">MariaDB 10.x / 11.x</option>
                      </select>
                    </div>
                    <div>
                      <label htmlFor="dp-databases-4" className="block text-[11px] font-medium text-dark-300 mb-1">Current Domain</label>
                      <input id="dp-databases-4"
                        type="text"
                        value={exportSourceDomain}
                        onChange={(e) => setExportSourceDomain(e.target.value)}
                        placeholder="e.g. current-site.test"
                        className="w-full bg-dark-900 border border-dark-600 rounded px-3 py-1.5 text-xs font-mono text-dark-100 focus:outline-none focus:border-rust-500"
                      />
                    </div>
                    <div>
                      <label htmlFor="dp-databases-5" className="block text-[11px] font-medium text-dark-300 mb-1">New / Target Domain (Optional)</label>
                      <input id="dp-databases-5"
                        type="text"
                        value={exportTargetDomain}
                        onChange={(e) => handleExportTargetDomainChange(e.target.value)}
                        placeholder="e.g. production.com (leave blank to keep)"
                        className="w-full bg-dark-900 border border-dark-600 rounded px-3 py-1.5 text-xs font-mono text-dark-100 focus:outline-none focus:border-rust-500"
                      />
                    </div>
                  </div>
                  <div className="flex flex-wrap items-center gap-3">
                    <label className="flex items-center gap-2 text-xs text-dark-200 cursor-pointer">
                      <input
                        type="checkbox"
                        checked={exportRenameDb}
                        onChange={(e) => setExportRenameDb(e.target.checked)}
                        className="rounded border-dark-600 text-rust-500 focus:ring-0 bg-dark-900"
                      />
                      Rename database in export according to updated domain
                    </label>
                    {exportRenameDb && (
                      <input
                        type="text"
                        value={exportNewDbName}
                        onChange={(e) => {
                          setExportNewDbName(e.target.value);
                          setExportDbNameEdited(true);
                        }}
                        placeholder="Exported database name"
                        className="flex-1 min-w-[180px] bg-dark-900 border border-dark-600 rounded px-3 py-1.5 text-xs font-mono text-dark-100 focus:outline-none focus:border-rust-500"
                      />
                    )}
                  </div>
                </div>
              </div>

              {/* Ready for download list */}
              <div className="bg-dark-800 rounded-lg border border-dark-600 overflow-hidden">
                <div className="px-5 py-3.5 border-b border-dark-600">
                  <h3 className="text-xs font-semibold uppercase font-mono tracking-wider text-dark-300">
                    Exported Dump Files Available for Download
                  </h3>
                </div>

                {dumpsError && (
                  <div className="p-4 text-xs text-danger-400 bg-danger-500/10 border-b border-danger-500/20">
                    {dumpsError}
                  </div>
                )}

                {dumpsLoading ? (
                  <div className="p-5 space-y-2.5" aria-label="Loading dumps">
                    {[1, 2, 3].map((i) => (
                      <div key={i} className="h-12 bg-dark-700/60 rounded animate-pulse" />
                    ))}
                  </div>
                ) : !dumpsError && dumps.length === 0 ? (
                  <div className="p-10 text-center text-xs text-dark-400">
                    No exported backups yet. Click &quot;Create Fresh Export&quot; above to dump this database.
                  </div>
                ) : !dumpsError ? (
                  <div className="divide-y divide-dark-700/60 font-mono text-xs">
                    {dumps.map((d) => (
                      <div key={d.filename} className="p-4 flex items-center justify-between gap-3 hover:bg-dark-700/20">
                        <div>
                          <div className="font-semibold text-dark-100">{d.filename}</div>
                          <div className="text-[11px] text-dark-400 mt-0.5">
                            {formatBytes(d.size_bytes)} &middot; {d.created_at}
                          </div>
                        </div>

                        <div className="flex items-center gap-2">
                          <a
                            href={withDesktopToken(
                              `/api/databases/${database.id}/dumps/${encodeURIComponent(d.filename)}/download`
                            )}
                            download={d.filename}
                            className="px-3 py-1.5 rounded bg-rust-500/15 text-rust-400 hover:bg-rust-500/25 transition-colors text-xs font-sans font-medium flex items-center gap-1.5"
                          >
                            <svg className="w-3.5 h-3.5" fill="none" viewBox="0 0 24 24" stroke="currentColor" strokeWidth={2}>
                              <path strokeLinecap="round" strokeLinejoin="round" d="M3 16.5v2.25A2.25 2.25 0 0 0 5.25 21h13.5A2.25 2.25 0 0 0 21 18.5V16.5M16.5 12 12 16.5m0 0L7.5 12m4.5 4.5V3" />
                            </svg>
                            Download (.sql.gz)
                          </a>
                          <button aria-label="Delete dump from disk"
                            onClick={() => handleDeleteDump(d.filename)}
                            disabled={deletingDump === d.filename}
                            className="p-1.5 rounded text-dark-400 hover:text-danger-400 hover:bg-danger-500/10 transition-colors"
                            title="Delete dump from disk"
                          >
                            <svg className="w-4 h-4" fill="none" viewBox="0 0 24 24" stroke="currentColor" strokeWidth={2}>
                              <path strokeLinecap="round" strokeLinejoin="round" d="m14.74 9-.346 9m-4.788 0L9.26 9m9.968-3.21c.342.052.682.107 1.022.166m-1.022-.165L18.16 19.673a2.25 2.25 0 0 1-2.244 2.077H8.084a2.25 2.25 0 0 1-2.244-2.077L4.772 5.79m14.456 0a48.108 48.108 0 0 0-3.478-.397m-12 .562c.34-.059.68-.114 1.022-.165m0 0a48.11 48.11 0 0 1 3.478-.397m7.5 0v-.916c0-1.18-.91-2.164-2.09-2.201a51.964 51.964 0 0 0-3.32 0c-1.18.037-2.09 1.022-2.09 2.201v.916m7.5 0a48.667 48.667 0 0 0-7.5 0" />
                            </svg>
                          </button>
                        </div>
                      </div>
                    ))}
                  </div>
                ) : null}
              </div>
            </div>
          )}

          {/* TAB 6: FIND & REPLACE */}
          {activeTab === "find_replace" && (
            <div className="space-y-4">
              <div className="bg-dark-800 rounded-lg border border-dark-600 p-5 space-y-4">
                <div>
                  <h3 className="text-sm font-semibold text-dark-100 font-mono">Find & Replace Across Table Data</h3>
                  <p className="text-xs text-dark-400 mt-1">
                    Indispensable for CMS migrations (e.g. updating WordPress URLs, HTTP to HTTPS, or replacing strings in bulk).
                  </p>
                </div>

                <div className="grid grid-cols-1 md:grid-cols-2 gap-4">
                  <div>
                    <label htmlFor="dp-databases-6" className="block text-xs font-medium text-dark-200 mb-1">Target Table</label>
                    <select id="dp-databases-6"
                      value={findTable}
                      onChange={(e) => setFindTable(e.target.value)}
                      className="w-full bg-dark-900 border border-dark-600 rounded px-3 py-2 text-xs font-mono text-dark-100 focus:outline-none"
                    >
                      {tables.map((t) => (
                        <option key={t} value={t}>{t}</option>
                      ))}
                    </select>
                  </div>

                  <div>
                    <label htmlFor="dp-databases-7" className="block text-xs font-medium text-dark-200 mb-1">Target Column</label>
                    <select id="dp-databases-7"
                      value={findColumn}
                      onChange={(e) => setFindColumn(e.target.value)}
                      className="w-full bg-dark-900 border border-dark-600 rounded px-3 py-2 text-xs font-mono text-dark-100 focus:outline-none"
                    >
                      {findColumnsList.map((c) => (
                        <option key={c} value={c}>{c}</option>
                      ))}
                    </select>
                  </div>

                  <div>
                    <label htmlFor="dp-databases-8" className="block text-xs font-medium text-dark-200 mb-1">Find String</label>
                    <input id="dp-databases-8"
                      type="text"
                      value={findText}
                      onChange={(e) => setFindText(e.target.value)}
                      placeholder="e.g. http://old-domain.com"
                      className="w-full bg-dark-900 border border-dark-600 rounded px-3 py-2 text-xs font-mono text-dark-100 focus:outline-none focus:border-rust-500"
                    />
                  </div>

                  <div>
                    <label htmlFor="dp-databases-9" className="block text-xs font-medium text-dark-200 mb-1">Replace With</label>
                    <input id="dp-databases-9"
                      type="text"
                      value={replaceText}
                      onChange={(e) => setReplaceText(e.target.value)}
                      placeholder="e.g. https://new-domain.com"
                      className="w-full bg-dark-900 border border-dark-600 rounded px-3 py-2 text-xs font-mono text-dark-100 focus:outline-none focus:border-rust-500"
                    />
                  </div>
                </div>

                <div className="flex flex-wrap items-center gap-3 pt-2">
                  <button
                    onClick={handlePreviewFind}
                    disabled={findLoading || !findText || !findTable || !findColumn}
                    className="px-4 py-2 bg-dark-700 text-dark-100 rounded text-xs font-medium hover:bg-dark-600 disabled:opacity-50 transition-colors"
                  >
                    Preview Matches Count
                  </button>
                  <button
                    onClick={handleExecuteReplace}
                    disabled={findLoading || !findText || !findTable || !findColumn}
                    className="px-4 py-2 bg-rust-500 text-white rounded text-xs font-medium hover:bg-rust-600 disabled:opacity-50 transition-colors"
                  >
                    Execute Replace
                  </button>

                  {previewMatchesCount !== null && (
                    <span className="text-xs font-mono text-accent-400">
                      Found {previewMatchesCount} matching row{previewMatchesCount !== 1 ? "s" : ""} in &quot;{findTable}.{findColumn}&quot;
                    </span>
                  )}
                </div>
              </div>
            </div>
          )}

          {activeTab === "maintenance" && (
            <Suspense
              fallback={
                <div className="space-y-3 py-4" aria-label="Loading maintenance tools">
                  <div className="h-16 bg-dark-700/60 rounded animate-pulse" />
                  <div className="h-24 bg-dark-700/60 rounded animate-pulse" />
                </div>
              }
            >
              <DatabaseMaintenanceTab
                databaseId={database.id}
                databaseName={database.name}
                engine={database.engine}
                onChanged={loadTables}
              />
            </Suspense>
          )}
        </div>
      </div>

      {/* Edit Row Modal */}
      <Modal
        isOpen={Boolean(editingRowModal && browseRows)}
        onClose={() => setEditingRowModal(null)}
        preventClose={savingRowModal}
        size="xl"
        title={<span className="font-mono text-sm">Edit Row in {selectedTable}</span>}
        bodyClassName="p-6 space-y-4"
        footer={
          <>
            <button
              type="button"
              onClick={() => setEditingRowModal(null)}
              disabled={savingRowModal}
              className="px-3 py-1.5 text-xs text-dark-300 hover:text-dark-100"
            >
              Cancel
            </button>
            <button
              type="button"
              onClick={handleSaveRowModal}
              disabled={savingRowModal}
              className="px-4 py-1.5 bg-rust-500 text-white rounded text-xs font-medium hover:bg-rust-600 disabled:opacity-50"
            >
              {savingRowModal ? "Saving..." : "Save Changes"}
            </button>
          </>
        }
      >
        {editingRowModal && browseRows && (
          <div className="space-y-3">
            {browseRows.columns.map((col) => (
              <div key={col}>
                <label htmlFor={`db-edit-col-${col}`} className="block text-xs font-mono text-dark-300 mb-1">{col}</label>
                <textarea
                  id={`db-edit-col-${col}`}
                  rows={String(editingRowModal.values[col] || "").length > 80 ? 3 : 1}
                  value={editingRowModal.values[col] ?? ""}
                  onChange={(e) =>
                    setEditingRowModal((prev) =>
                      prev ? { ...prev, values: { ...prev.values, [col]: e.target.value } } : prev
                    )
                  }
                  placeholder="Type NULL to set SQL NULL"
                  className="w-full bg-dark-900 border border-dark-600 rounded px-3 py-1.5 text-xs font-mono text-dark-100 focus:outline-none focus:border-rust-500"
                />
              </div>
            ))}
          </div>
        )}
      </Modal>

      {/* Insert Row Modal */}
      <Modal
        isOpen={showInsertModal}
        onClose={() => setShowInsertModal(false)}
        preventClose={inserting}
        size="xl"
        title={<span className="font-mono text-sm">Insert Row into {selectedTable}</span>}
        bodyClassName="p-6 space-y-4"
        footer={
          <>
            <button
              type="button"
              onClick={() => setShowInsertModal(false)}
              disabled={inserting}
              className="px-3 py-1.5 text-xs text-dark-300 hover:text-dark-100"
            >
              Cancel
            </button>
            <button
              type="button"
              onClick={handleInsertRow}
              disabled={inserting}
              className="px-4 py-1.5 bg-rust-500 text-white rounded text-xs font-medium hover:bg-rust-600 disabled:opacity-50"
            >
              {inserting ? "Inserting..." : "Insert Record"}
            </button>
          </>
        }
      >
        <div className="space-y-3">
          {(browseRows?.columns || []).map((col) => (
            <div key={col}>
              <label htmlFor={`db-insert-col-${col}`} className="block text-xs font-mono text-dark-300 mb-1">{col}</label>
              <input
                id={`db-insert-col-${col}`}
                type="text"
                value={insertColValues[col] || ""}
                onChange={(e) => setInsertColValues((v) => ({ ...v, [col]: e.target.value }))}
                placeholder="Leave empty for DEFAULT or auto-increment"
                className="w-full bg-dark-900 border border-dark-600 rounded px-3 py-1.5 text-xs font-mono text-dark-100 focus:outline-none focus:border-rust-500"
              />
            </div>
          ))}
        </div>
      </Modal>

      {/* Add Column Modal */}
      <Modal
        isOpen={showAddColumnModal}
        onClose={() => setShowAddColumnModal(false)}
        size="md"
        title={<span className="font-mono text-sm">Add Column to {selectedTable}</span>}
        bodyClassName="p-6"
      >
        <form onSubmit={handleAddColumn} className="space-y-3">
          <div>
            <label htmlFor="db-new-col-name" className="block text-xs font-medium text-dark-200 mb-1">Column Name</label>
            <input
              id="db-new-col-name"
              type="text"
              required
              value={newColName}
              onChange={(e) => setNewColName(e.target.value)}
              placeholder="e.g. status, bio, rating"
              className="w-full bg-dark-900 border border-dark-600 rounded px-3 py-1.5 text-xs font-mono text-dark-100 focus:outline-none focus:border-rust-500"
            />
          </div>
          <div>
            <label htmlFor="db-new-col-type" className="block text-xs font-medium text-dark-200 mb-1">Data Type</label>
            <input
              id="db-new-col-type"
              type="text"
              required
              value={newColType}
              onChange={(e) => setNewColType(e.target.value)}
              placeholder="VARCHAR(255), INT, TEXT, TIMESTAMP"
              className="w-full bg-dark-900 border border-dark-600 rounded px-3 py-1.5 text-xs font-mono text-dark-100 focus:outline-none focus:border-rust-500"
            />
          </div>
          <div className="flex items-center gap-2">
            <input
              type="checkbox"
              id="col-nullable-chk"
              checked={newColNullable}
              onChange={(e) => setNewColNullable(e.target.checked)}
              className="rounded border-dark-600 text-rust-500 focus:ring-0 bg-dark-900"
            />
            <label htmlFor="col-nullable-chk" className="text-xs text-dark-200 cursor-pointer">
              Nullable (Allow NULL)
            </label>
          </div>
          <div>
            <label htmlFor="db-new-col-default" className="block text-xs font-medium text-dark-200 mb-1">Default Value (Optional)</label>
            <input
              id="db-new-col-default"
              type="text"
              value={newColDefault}
              onChange={(e) => setNewColDefault(e.target.value)}
              className="w-full bg-dark-900 border border-dark-600 rounded px-3 py-1.5 text-xs font-mono text-dark-100 focus:outline-none"
            />
          </div>
          <div className="flex justify-end gap-2 pt-3 border-t border-dark-600">
            <button
              type="button"
              onClick={() => setShowAddColumnModal(false)}
              className="px-3 py-1.5 text-xs text-dark-300 hover:text-dark-100"
            >
              Cancel
            </button>
            <button
              type="submit"
              className="px-4 py-1.5 bg-rust-500 text-white rounded text-xs font-medium hover:bg-rust-600"
            >
              Add Column
            </button>
          </div>
        </form>
      </Modal>

      {/* Create Table Modal */}
      <Modal
        isOpen={showCreateTableModal}
        onClose={() => setShowCreateTableModal(false)}
        size="md"
        title={<span className="font-mono text-sm">Create New Table</span>}
        bodyClassName="p-6"
      >
        <form onSubmit={handleCreateTable} className="space-y-3">
          <div>
            <label htmlFor="db-new-table-name" className="block text-xs font-medium text-dark-200 mb-1">Table Name</label>
            <input
              id="db-new-table-name"
              type="text"
              required
              value={newTableName}
              onChange={(e) => setNewTableName(e.target.value)}
              placeholder="e.g. products, customers"
              pattern="[a-zA-Z0-9_]+"
              className="w-full bg-dark-900 border border-dark-600 rounded px-3 py-1.5 text-xs font-mono text-dark-100 focus:outline-none focus:border-rust-500"
            />
            <p className="text-[10px] text-dark-400 mt-1">
              Will be initialized with standard <code>id</code> primary key and <code>created_at</code> timestamp.
            </p>
          </div>
          <div className="flex justify-end gap-2 pt-3 border-t border-dark-600">
            <button
              type="button"
              onClick={() => setShowCreateTableModal(false)}
              className="px-3 py-1.5 text-xs text-dark-300 hover:text-dark-100"
            >
              Cancel
            </button>
            <button
              type="submit"
              className="px-4 py-1.5 bg-rust-500 text-white rounded text-xs font-medium hover:bg-rust-600"
            >
              Create Table
            </button>
          </div>
        </form>
      </Modal>
    </div>
  );
}

/* ─── Main Databases Page ───────────────────────────────────────── */

export default function Databases() {
  const [databases, setDatabases] = useState<Database[]>([]);
  const [sites, setSites] = useState<Site[]>([]);
  const [stacks, setStacks] = useState<Stack[]>([]);
  const [loading, setLoading] = useState(true);
  const [showForm, setShowForm] = useState(false);
  const [error, setError] = useState("");
  const [successMsg, setSuccessMsg] = useState("");

  // Form state. GH #64: a database is now owned by a Site OR a Stack — never both
  // (chk_databases_owner). Stacks are admin-only throughout the panel, so ownerType
  // only ever offers "stack" for admins; a non-admin's request is unaffected.
  const desktop = isDesktopApp();
  const [ownerType, setOwnerType] = useState<"site" | "stack">("site");
  const [siteId, setSiteId] = useState("");
  const [stackId, setStackId] = useState("");
  const [dbName, setDbName] = useState("");
  const [engine, setEngine] = useState(desktop ? "sqlite" : "mariadb");
  const [submitting, setSubmitting] = useState(false);
  const [dbSizes, setDbSizes] = useState<Record<string, number>>({});

  // Delete state
  const [deletingId, setDeletingId] = useState<string | null>(null);
  const [confirmDeleteId, setConfirmDeleteId] = useState<string | null>(null);

  // Credentials state
  const [credentialsId, setCredentialsId] = useState<string | null>(null);
  const [credentials, setCredentials] = useState<Credentials | null>(null);
  const [credentialsLoading, setCredentialsLoading] = useState(false);
  const { copiedKey: copied, copy: copyToClipboard } = useCopyToClipboard();
  const [searchParams] = useSearchParams();
  const dbIdParam = searchParams.get("dbId") || "";
  const searchParam = searchParams.get("search") || "";
  const autoOpenParam = searchParams.get("autoOpen") === "true";
  const [search, setSearch] = useState(searchParam);
  const [displayCount, setDisplayCount] = useState(25);
  const [mariadbStatus, setMariadbStatus] = useState<{ installed?: boolean; running?: boolean; port?: number } | null>(null);
  const [mariadbInstallId, setMariadbInstallId] = useState<string | null>(null);

  useEffect(() => {
    if (searchParam) {
      setSearch(searchParam);
    }
  }, [searchParam]);

  // Advanced Database Manager & Lethal Confirmation states
  const [manageDb, setManageDb] = useState<{ db: Database; tab?: ManagerTab } | null>(null);
  const [deleteTargetDb, setDeleteTargetDb] = useState<Database | null>(null);
  const [showCleanupModal, setShowCleanupModal] = useState(false);
  const [viewMode, setViewMode] = useState<"table" | "grid">("table");
  const [sortBy, setSortBy] = useState<"name" | "engine" | "port" | "created">("name");
  const [sortOrder, setSortOrder] = useState<"asc" | "desc">("asc");
  const [activeMenuDbId, setActiveMenuDbId] = useState<string | null>(null);

  const { user } = useAuth();
  const isAdmin = user?.role === "admin";

  // Password reset state
  const [resettingPw, setResettingPw] = useState<string | null>(null);
  const [pwResetSuccess, setPwResetSuccess] = useState<string | null>(null);

  const fetchData = async () => {
    try {
      const [dbs, sitesData, stacksData] = await Promise.all([
        api.get<Database[]>("/databases"),
        api.get<Site[]>("/sites"),
        !desktop && isAdmin
          ? api.get<Stack[]>("/stacks").catch(() => [] as Stack[])
          : Promise.resolve([] as Stack[]),
      ]);
      setDatabases(dbs);
      setSites(sitesData);
      setStacks(stacksData);
      api.get<{ sizes?: Record<string, number> }>("/databases/sizes")
        .then((res) => { if (res.sizes) setDbSizes(res.sizes); })
        .catch(() => {});
    } catch (e) {
      setError(e instanceof Error ? e.message : "Failed to load data");
    } finally {
      setLoading(false);
    }
  };

  useEffect(() => {
    fetchData();
    if (desktop) {
      api.get<{ installed?: boolean; running?: boolean; port?: number }>("/mariadb/status")
        .then(setMariadbStatus)
        .catch(() => {});
    }
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [isAdmin, desktop]);

  useEffect(() => {
    if (autoOpenParam && databases.length > 0 && (dbIdParam || searchParam)) {
      const match =
        (dbIdParam ? databases.find((db) => db.id === dbIdParam) : undefined) ||
        (searchParam
          ? databases.find((db) => db.name.toLowerCase() === searchParam.toLowerCase()) ||
            databases.find((db) => db.name.toLowerCase().includes(searchParam.toLowerCase()))
          : undefined);
      if (match) {
        setManageDb({ db: match, tab: "browse" });
        if (searchParam && !match.name.toLowerCase().includes(searchParam.toLowerCase())) {
          setSearch("");
        }
      }
    }
  }, [autoOpenParam, dbIdParam, searchParam, databases]);

  const handleCreate = async (e: FormEvent) => {
    e.preventDefault();
    setError("");
    setSuccessMsg("");
    setSubmitting(true);
    try {
      await api.post("/databases", {
        site_id: ownerType === "site" ? siteId : undefined,
        stack_id: ownerType === "stack" ? stackId : undefined,
        name: dbName,
        engine,
      });
      setShowForm(false);
      setSuccessMsg(`Database "${dbName}" created`);
      showGlobalNotification("success", `Database "${dbName}" created`);
      setDbName("");
      fetchData();
    } catch (err) {
      setError(err instanceof Error ? err.message : "Failed to create database");
    } finally {
      setSubmitting(false);
    }
  };

  const handleDelete = async (id: string) => {
    setDeletingId(id);
    setSuccessMsg("");
    setError("");
    try {
      await api.delete(`/databases/${id}`);
      setConfirmDeleteId(null);
      showGlobalNotification("success", "Database deleted successfully");
      if (credentialsId === id) {
        setCredentialsId(null);
        setCredentials(null);
      }
      fetchData();
    } catch (err) {
      const msg = err instanceof Error ? err.message : "Delete failed";
      setError(msg);
      showGlobalNotification("error", msg);
    } finally {
      setDeletingId(null);
    }
  };

  const toggleCredentials = async (id: string) => {
    if (credentialsId === id) {
      setCredentialsId(null);
      setCredentials(null);
      return;
    }
    setCredentialsId(id);
    setCredentials(null);
    setCredentialsLoading(true);
    try {
      const creds = await api.get<Credentials>(`/databases/${id}/credentials`);
      setCredentials(creds);
    } catch (err) {
      setError(err instanceof Error ? err.message : "Failed to load credentials");
      setCredentialsId(null);
    } finally {
      setCredentialsLoading(false);
    }
  };

  const handleResetPassword = async (id: string) => {
    setResettingPw(id);
    setPwResetSuccess(null);
    setError("");
    try {
      const res = await api.post<{ ok: boolean; password: string }>(
        `/databases/${id}/reset-password`
      );
      setPwResetSuccess(res.password);
      // Show the new credentials panel with refreshed data
      setCredentialsId(id);
      setCredentials(null);
      setCredentialsLoading(true);
      try {
        const creds = await api.get<Credentials>(`/databases/${id}/credentials`);
        setCredentials(creds);
      } catch {
        // Credentials will be stale but password is shown in success message
      } finally {
        setCredentialsLoading(false);
      }
    } catch (err) {
      setError(err instanceof Error ? err.message : "Password reset failed");
    } finally {
      setResettingPw(null);
    }
  };

  const getSiteDomain = (siteId: string) =>
    sites.find((s) => s.id === siteId)?.domain || "Unknown";

  const getStackName = (stackId: string) =>
    stacks.find((s) => s.id === stackId)?.name || "Unknown stack";

  const getOwnerLabel = (db: Database) =>
    db.stack_id ? getStackName(db.stack_id) : getSiteDomain(db.site_id ?? "");

  // Advanced Database Manager mode
  if (manageDb) {
    const linkedSiteDomain = manageDb.db.site_id
      ? sites.find((s) => s.id === manageDb.db.site_id)?.domain || ""
      : "";
    return (
      <div className="p-6 lg:p-8">
        <AdvancedDatabaseManager
          database={manageDb.db}
          currentSiteDomain={linkedSiteDomain}
          initialTab={manageDb.tab}
          onDatabaseRenamed={(newDbId, newDbName) => {
            setManageDb((prev) =>
              prev ? { ...prev, db: { ...prev.db, id: newDbId, name: newDbName } } : null
            );
            fetchData();
          }}
          onClose={() => {
            setManageDb(null);
            fetchData();
          }}
        />
      </div>
    );
  }

  return (
    <div className="animate-fade-up">
      <div className="page-header">
        <div>
          <div className="flex items-center gap-2">
            <h1 className="page-header-title">Databases</h1>
            <MetricInfoTip
              label="Database Provisioning & Browser"
              description={
                desktop
                  ? "Create and inspect local SQLite, portable MariaDB, or local PostgreSQL databases with an inline SQL browser, schema viewer, and import/export."
                  : "Provision MariaDB 11 or PostgreSQL 16 databases attached to a site or stack, with credentials, SQL browser, and import/export."
              }
              items={
                desktop
                  ? [
                      "SQLite runs zero-config locally; portable MariaDB can be installed and started on this page.",
                      "Click any database name to browse tables, run SQL queries, and manage cleanup.",
                    ]
                  : [
                      "Attach a database to a Site or Stack so containers reach it by database name on the internal network.",
                      "Use Cleanup & Optimize to inspect storage usage and run maintenance tasks.",
                    ]
              }
            />
          </div>
          <p className="page-header-subtitle">Create and manage your databases</p>
        </div>
        <div className="flex items-center gap-2 flex-wrap">
          <input
            type="text"
            value={search}
            onChange={(e) => setSearch(e.target.value)}
            placeholder="Search databases..."
            className="px-3 py-1.5 bg-dark-800 border border-dark-600 rounded-lg text-sm text-dark-100 placeholder-dark-400 focus:outline-none focus:border-dark-400 w-36 sm:w-48"
          />
          <select
            value={sortBy}
            onChange={(e) => setSortBy(e.target.value as any)}
            className="px-2.5 py-1.5 bg-dark-800 border border-dark-600 rounded-lg text-xs text-dark-100 focus:outline-none"
            aria-label="Sort databases"
          >
            <option value="name">Name (A-Z)</option>
            <option value="engine">Engine</option>
            <option value="port">Port</option>
            <option value="created">Created Date</option>
          </select>
          <button
            type="button"
            onClick={() => setSortOrder(o => o === "asc" ? "desc" : "asc")}
            className="p-1.5 bg-dark-800 border border-dark-600 rounded-lg text-dark-200 hover:text-dark-50 text-xs font-mono"
            title={sortOrder === "asc" ? "Ascending order" : "Descending order"}
            aria-label={sortOrder === "asc" ? "Sort ascending (click to switch to descending)" : "Sort descending (click to switch to ascending)"}
          >
            {sortOrder === "asc" ? "↑" : "↓"}
          </button>
          <div className="flex items-center bg-dark-800 border border-dark-600 rounded-lg p-0.5">
            <button
              onClick={() => setViewMode("table")}
              className={`p-1.5 rounded ${viewMode === "table" ? "bg-dark-700 text-dark-50" : "text-dark-400 hover:text-dark-200"}`}
              title="Table view"
              aria-label="Table view"
            >
              <svg className="w-4 h-4" fill="none" viewBox="0 0 24 24" stroke="currentColor">
                <path strokeLinecap="round" strokeLinejoin="round" strokeWidth={2} d="M4 6h16M4 12h16M4 18h16" />
              </svg>
            </button>
            <button
              onClick={() => setViewMode("grid")}
              className={`p-1.5 rounded ${viewMode === "grid" ? "bg-dark-700 text-dark-50" : "text-dark-400 hover:text-dark-200"}`}
              title="Grid / Card view"
              aria-label="Grid view"
            >
              <svg className="w-4 h-4" fill="none" viewBox="0 0 24 24" stroke="currentColor">
                <path strokeLinecap="round" strokeLinejoin="round" strokeWidth={2} d="M4 6a2 2 0 012-2h2a2 2 0 012 2v2a2 2 0 01-2 2H6a2 2 0 01-2-2V6zM14 6a2 2 0 012-2h2a2 2 0 012 2v2a2 2 0 01-2 2h-2a2 2 0 01-2-2V6zM4 16a2 2 0 012-2h2a2 2 0 012 2v2a2 2 0 01-2 2H6a2 2 0 01-2-2v-2zM14 16a2 2 0 012-2h2a2 2 0 012 2v2a2 2 0 01-2 2h-2a2 2 0 01-2-2v-2z" />
              </svg>
            </button>
          </div>
          <button
            type="button"
            onClick={() => setShowCleanupModal(true)}
            className="px-3.5 py-2 bg-dark-800 border border-dark-600 text-dark-100 rounded-lg text-sm font-medium hover:bg-dark-700 transition-colors"
          >
            Cleanup &amp; Optimize
          </button>
          <button
            onClick={() => setShowForm(!showForm)}
            className="px-4 py-2 bg-rust-500 text-white rounded-lg text-sm font-medium hover:bg-rust-600 transition-colors"
          >
            {showForm ? "Cancel" : "Create Database"}
          </button>
        </div>
      </div>

      <div className="p-6 lg:p-8">

      {error && (
        <div role="alert" className="bg-danger-500/10 text-danger-400 text-sm px-4 py-3 rounded-lg border border-danger-500/20 mb-4">
          {error}
          <button onClick={() => setError("")} className="float-right font-bold" aria-label="Close error">
            &times;
          </button>
        </div>
      )}

      {successMsg && (
        <div className="bg-rust-500/10 text-rust-400 text-sm px-4 py-3 rounded-lg border border-rust-500/20 mb-4">
          {successMsg}
          <button onClick={() => setSuccessMsg("")} className="float-right font-bold" aria-label="Dismiss">
            &times;
          </button>
        </div>
      )}

      {/* Create form */}
      {showForm && (
        <form
          onSubmit={handleCreate}
          className="bg-dark-800 rounded-lg border border-dark-500 p-5 mb-6 space-y-4"
        >
          {/* Owner type toggle — Stacks are admin-only throughout the panel, so this
              only appears once the operator has at least one to pick from. Everyone
              else keeps the plain Site picker unchanged. */}
          {isAdmin && stacks.length > 0 && (
            <div className="flex gap-2" role="radiogroup" aria-label="Database owner type">
              {(["site", "stack"] as const).map((t) => (
                <button
                  key={t}
                  type="button"
                  role="radio"
                  aria-checked={ownerType === t}
                  onClick={() => {
                    setOwnerType(t);
                    setSiteId("");
                    setStackId("");
                    setDbName("");
                  }}
                  className={`px-3 py-1.5 rounded-lg text-xs font-medium border transition-colors ${
                    ownerType === t
                      ? "bg-rust-500/10 text-rust-400 border-rust-500/30"
                      : "text-dark-300 border-dark-600 hover:text-dark-100 hover:border-dark-400"
                  }`}
                >
                  {t === "site" ? "Owned by a Site" : "Owned by a Stack"}
                </button>
              ))}
            </div>
          )}
          <div className="grid grid-cols-1 md:grid-cols-3 gap-4">
            {ownerType === "site" ? (
              <div>
                <label htmlFor="db-site" className="block text-sm font-medium text-dark-100 mb-1">
                  Site
                </label>
                <select
                  id="db-site"
                  value={siteId}
                  onChange={(e) => {
                    const val = e.target.value;
                    setSiteId(val);
                    if (val) {
                      const selectedSite = sites.find((s) => s.id === val);
                      if (selectedSite) {
                        setDbName(selectedSite.domain.replace(/\./g, '_').replace(/-/g, '_'));
                      }
                    }
                  }}
                  className="w-full px-3 py-2.5 border border-dark-500 rounded-lg focus:ring-2 focus:ring-accent-500 focus:border-accent-500 outline-none text-sm bg-dark-800"
                >
                  <option value="">-- Select a site --</option>
                  {sites.map((s) => (
                    <option key={s.id} value={s.id}>
                      {s.domain}
                    </option>
                  ))}
                </select>
              </div>
            ) : (
              <div>
                <label htmlFor="db-stack" className="block text-sm font-medium text-dark-100 mb-1">
                  Stack
                </label>
                <select
                  id="db-stack"
                  value={stackId}
                  onChange={(e) => {
                    const val = e.target.value;
                    setStackId(val);
                    if (val) {
                      const selectedStack = stacks.find((s) => s.id === val);
                      if (selectedStack) {
                        setDbName(selectedStack.name.replace(/[^a-zA-Z0-9]/g, '_'));
                      }
                    }
                  }}
                  className="w-full px-3 py-2.5 border border-dark-500 rounded-lg focus:ring-2 focus:ring-accent-500 focus:border-accent-500 outline-none text-sm bg-dark-800"
                >
                  <option value="">-- Select a stack --</option>
                  {stacks.map((s) => (
                    <option key={s.id} value={s.id}>
                      {s.name}
                    </option>
                  ))}
                </select>
                <p className="text-xs text-dark-300 mt-1">
                  Reachable from the stack's own containers at this database's name — no
                  extra networking to configure.
                </p>
              </div>
            )}
            <div>
              <label htmlFor="db-name" className="block text-sm font-medium text-dark-100 mb-1">
                Database Name
              </label>
              <input
                id="db-name"
                type="text"
                value={dbName}
                onChange={(e) => setDbName(e.target.value)}
                required
                placeholder="my_database"
                pattern="[a-zA-Z0-9][a-zA-Z0-9_]*"
                title="Letters, numbers and underscores. Must start with a letter or a number."
                className="w-full px-3 py-2.5 border border-dark-500 rounded-lg focus:ring-2 focus:ring-accent-500 focus:border-accent-500 outline-none text-sm"
              />
              <p className="text-xs text-dark-300 mt-1">Letters, numbers and underscores — must start with a letter or a number</p>
            </div>
            <div>
              <label htmlFor="db-engine" className="block text-sm font-medium text-dark-100 mb-1">
                Engine
              </label>
              <select
                id="db-engine"
                value={engine}
                onChange={(e) => setEngine(e.target.value)}
                className="w-full px-3 py-2.5 border border-dark-500 rounded-lg focus:ring-2 focus:ring-accent-500 focus:border-accent-500 outline-none text-sm bg-dark-800"
              >
                {desktop && <option value="sqlite">SQLite (Local embedded DB)</option>}
                <option value="mariadb">MariaDB 11 (MySQL-compatible)</option>
                <option value="postgres">PostgreSQL 16</option>
              </select>
              <p className="text-xs text-dark-300 mt-1">
                {desktop
                  ? "SQLite runs zero-config locally; MariaDB or PostgreSQL if installed locally"
                  : "MariaDB 11 (MySQL-compatible) or PostgreSQL 16"}
              </p>
            </div>
          </div>
          <div className="flex gap-3">
            <button
              type="submit"
              disabled={submitting}
              className="flex items-center gap-2 px-6 py-2.5 bg-rust-500 text-white rounded-lg text-sm font-medium hover:bg-rust-600 disabled:opacity-50 transition-colors"
            >
              {submitting && <span className="w-4 h-4 border-2 border-white/30 border-t-white rounded-full animate-spin" />}
              {submitting ? "Creating..." : "Create Database"}
            </button>
            <button
              type="button"
              onClick={() => setShowForm(false)}
              className="px-4 py-2 text-sm text-dark-300 border border-dark-600 rounded-lg hover:text-dark-100 hover:border-dark-400 transition-colors"
            >
              Cancel
            </button>
          </div>
        </form>
      )}

      {desktop && mariadbStatus && (
        <div className="mb-4 rounded-lg border border-dark-600 bg-dark-800/80 p-4 space-y-3">
          <div className="flex flex-wrap items-center justify-between gap-3">
            <div>
              <div className="flex items-center gap-2">
                <h2 className="text-sm font-semibold text-dark-50">Portable MariaDB (Open-Source MySQL Server)</h2>
                <span className={`px-2 py-0.5 rounded text-[11px] font-medium ${mariadbStatus.running ? "bg-rust-500/15 text-rust-400" : mariadbStatus.installed ? "bg-warn-500/15 text-warn-400" : "bg-dark-700 text-dark-300"}`}>
                  {mariadbStatus.running ? `Running on port ${mariadbStatus.port || 3306}` : mariadbStatus.installed ? "Installed (Stopped)" : "Not Installed"}
                </span>
              </div>
              <p className="text-xs text-dark-300 mt-1">
                Install and run a bundled portable MariaDB server for WordPress and MySQL-compatible databases alongside SQLite.
              </p>
            </div>
            <div className="flex items-center gap-2">
              {!mariadbStatus.installed ? (
                <button
                  type="button"
                  disabled={Boolean(mariadbInstallId)}
                  onClick={async () => {
                    setError("");
                    try {
                      const res = await api.post<{ install_id?: string }>("/mariadb/install", {});
                      if (res.install_id) setMariadbInstallId(res.install_id);
                    } catch (e) {
                      setError(e instanceof Error ? e.message : "Failed to install MariaDB");
                    }
                  }}
                  className="px-3 py-1.5 bg-rust-500 hover:bg-rust-600 disabled:opacity-50 text-white rounded-lg text-xs font-medium transition-colors"
                >
                  {mariadbInstallId ? "Installing..." : "Download & Install MariaDB"}
                </button>
              ) : mariadbStatus.running ? (
                <button
                  type="button"
                  onClick={async () => {
                    try {
                      await api.post("/mariadb/stop", {});
                      const st = await api.get<{ installed?: boolean; running?: boolean; port?: number }>("/mariadb/status");
                      setMariadbStatus(st);
                      showGlobalNotification("info", "MariaDB stopped");
                    } catch (e) {
                      setError(e instanceof Error ? e.message : "Failed to stop MariaDB");
                    }
                  }}
                  className="px-3 py-1.5 bg-dark-700 hover:bg-dark-600 text-dark-100 rounded-lg text-xs font-medium border border-dark-500 transition-colors"
                >
                  Stop MariaDB
                </button>
              ) : (
                <button
                  type="button"
                  onClick={async () => {
                    try {
                      await api.post("/mariadb/start", {});
                      const st = await api.get<{ installed?: boolean; running?: boolean; port?: number }>("/mariadb/status");
                      setMariadbStatus(st);
                      fetchData();
                      showGlobalNotification("success", "MariaDB started");
                    } catch (e) {
                      setError(e instanceof Error ? e.message : "Failed to start MariaDB");
                    }
                  }}
                  className="px-3 py-1.5 bg-rust-500 hover:bg-rust-600 text-white rounded-lg text-xs font-medium transition-colors"
                >
                  Start MariaDB
                </button>
              )}
            </div>
          </div>
          {mariadbInstallId && (
            <ProvisionLog
              sseUrl={`/api/services/install/${mariadbInstallId}/log`}
              title="MariaDB Download & Setup"
              onComplete={() => {
                setMariadbInstallId(null);
                api.get<{ installed?: boolean; running?: boolean; port?: number }>("/mariadb/status")
                  .then((st) => {
                    setMariadbStatus(st);
                    if (st.installed) {
                      fetchData();
                      showGlobalNotification("success", "Portable MariaDB installed and ready");
                    }
                  })
                  .catch(() => {});
              }}
            />
          )}
        </div>
      )}

      {/* Database list */}
      {loading ? (
        <div className="bg-dark-800 rounded-lg border border-dark-500 animate-pulse">
          {[...Array(3)].map((_, i) => (
            <div key={i} className="px-5 py-4 border-b border-dark-600 last:border-0">
              <div className="h-5 bg-dark-700 rounded w-48" />
            </div>
          ))}
        </div>
      ) : !showForm && databases.length === 0 ? (
        <div className="bg-dark-800 rounded-lg border border-dark-500 p-12 text-center">
          <svg
            className="w-12 h-12 mx-auto text-dark-300 mb-4"
            fill="none"
            viewBox="0 0 24 24"
            stroke="currentColor"
            strokeWidth={1}
            aria-hidden="true"
          >
            <path
              strokeLinecap="round"
              strokeLinejoin="round"
              d="M20.25 6.375c0 2.278-3.694 4.125-8.25 4.125S3.75 8.653 3.75 6.375m16.5 0c0-2.278-3.694-4.125-8.25-4.125S3.75 4.097 3.75 6.375m16.5 0v11.25c0 2.278-3.694 4.125-8.25 4.125s-8.25-1.847-8.25-4.125V6.375m16.5 0v3.75m-16.5-3.75v3.75m16.5 0v3.75C20.25 16.153 16.556 18 12 18s-8.25-1.847-8.25-4.125v-3.75m16.5 0c0 2.278-3.694 4.125-8.25 4.125s-8.25-1.847-8.25-4.125"
            />
          </svg>
          <p className="text-dark-200 font-medium">No databases yet</p>
          <p className="text-dark-300 text-sm mt-2 max-w-md mx-auto">
            {desktop
              ? "Create local MariaDB databases or connect existing SQLite/MariaDB databases for your sites."
              : "Create MySQL or PostgreSQL databases with automatic Docker containers, user management, and a built-in SQL browser."}
          </p>
          <button onClick={() => setShowForm(true)} className="mt-3 px-4 py-2 bg-rust-500 text-white rounded-lg text-sm font-medium hover:bg-rust-600 transition-colors">
            Create your first database
          </button>
        </div>
      ) : databases.length > 0 ? (
        <div className="space-y-4">
          {(() => {
            const filtered = databases
              .filter((db) => db.name.toLowerCase().includes(search.toLowerCase()) || db.engine.toLowerCase().includes(search.toLowerCase()))
              .sort((a, b) => {
                let cmp = 0;
                if (sortBy === "name") cmp = a.name.localeCompare(b.name);
                else if (sortBy === "engine") cmp = a.engine.localeCompare(b.engine);
                else if (sortBy === "port") cmp = (a.port || 0) - (b.port || 0);
                else if (sortBy === "created") cmp = new Date(a.created_at).getTime() - new Date(b.created_at).getTime();
                return sortOrder === "asc" ? cmp : -cmp;
              });
            const displayed = filtered.slice(0, displayCount);
            const remaining = filtered.length - displayed.length;

            if (filtered.length === 0) {
              return (
                <div className="bg-dark-800 rounded-lg border border-dark-500 p-10 text-center">
                  <svg className="w-10 h-10 mx-auto text-dark-400 mb-3" fill="none" viewBox="0 0 24 24" stroke="currentColor" strokeWidth={1.5} aria-hidden="true">
                    <path strokeLinecap="round" strokeLinejoin="round" d="m21 21-5.197-5.197m0 0A7.5 7.5 0 1 0 5.196 5.196a7.5 7.5 0 0 0 10.607 10.607Z" />
                  </svg>
                  <p className="text-dark-100 font-medium text-base">
                    No matching databases
                  </p>
                  <p className="text-dark-300 text-xs mt-1">
                    {search.trim()
                      ? `No databases match "${search.trim()}". Clear the search filter to see all ${databases.length} database${databases.length === 1 ? "" : "s"}.`
                      : `Clear the search filter to see all ${databases.length} database${databases.length === 1 ? "" : "s"}.`}
                  </p>
                  {search && (
                    <button
                      type="button"
                      onClick={() => setSearch("")}
                      className="mt-4 px-4 py-2 bg-dark-700 hover:bg-dark-600 text-dark-100 border border-dark-500 rounded-lg text-xs font-medium transition-colors"
                    >
                      Clear Search
                    </button>
                  )}
                </div>
              );
            }

            if (viewMode === "grid") {
              return (
                <>
                  <div className="grid grid-cols-1 md:grid-cols-2 lg:grid-cols-3 gap-4">
                    {displayed.map((db) => (
                      <div
                        key={db.id}
                        className="bg-dark-800 rounded-lg border border-dark-600 hover:border-dark-400 p-5 transition-all flex flex-col justify-between"
                      >
                        <div>
                          <div className="flex items-start justify-between gap-2 mb-3">
                            <div className="flex items-center gap-2">
                              <span className="p-2 bg-dark-700 rounded-lg text-rust-400">
                                <svg className="w-5 h-5" fill="none" viewBox="0 0 24 24" stroke="currentColor">
                                  <path strokeLinecap="round" strokeLinejoin="round" strokeWidth={2} d="M4 7v10c0 2 1.5 3 3.5 3s3.5-1 3.5-3V7M4 7c0-2 1.5-3 3.5-3s3.5 1 3.5 3M4 7c0 2 1.5 3 3.5 3s3.5-1 3.5-3m7-3v10c0 2 1.5 3 3.5 3s3.5-1 3.5-3V4m0 0c0-2 1.5-3 3.5-3s3.5 1 3.5 3m0 0c0 2 1.5 3 3.5 3s3.5-1 3.5-3" />
                                </svg>
                              </span>
                              <div>
                                <button
                                  onClick={() => setManageDb({ db, tab: "browse" })}
                                  className="text-sm font-bold text-dark-50 hover:text-rust-400 font-mono text-left transition-colors cursor-pointer block"
                                  title="Click to open in Database Browser"
                                >
                                  {db.name}
                                </button>
                                <span className="inline-block px-2 py-0.5 mt-0.5 rounded text-[10px] font-medium bg-dark-700 text-dark-200 uppercase tracking-wide">
                                  {engineLabels[db.engine] || db.engine}
                                </span>
                              </div>
                            </div>
                            <div className="flex flex-col items-end text-xs font-mono text-dark-300">
                              <span>Port: {db.port || "—"}</span>
                              {(dbSizes[db.id] ?? dbSizes[db.name]) !== undefined && (
                                <span className="text-rust-400 font-medium text-[11px] mt-0.5">{formatBytes(dbSizes[db.id] ?? dbSizes[db.name])}</span>
                              )}
                            </div>
                          </div>

                          <div className="space-y-1.5 text-xs text-dark-300 mb-4">
                            <div className="flex justify-between">
                              <span>Owner:</span>
                              <span className="text-dark-100 font-mono">{getOwnerLabel(db)}</span>
                            </div>
                            <div className="flex justify-between">
                              <span>Created:</span>
                              <span className="text-dark-200">{formatDate(db.created_at)}</span>
                            </div>
                          </div>
                        </div>

                        <div className="pt-3 border-t border-dark-700/60 flex items-center justify-between gap-2">
                          <button
                            onClick={() => setManageDb({ db, tab: "browse" })}
                            className="flex-1 py-1.5 px-3 bg-rust-500 hover:bg-rust-600 text-white rounded text-xs font-medium transition-colors text-center"
                          >
                            Manage
                          </button>
                          <button
                            onClick={() => toggleCredentials(db.id)}
                            className="py-1.5 px-3 bg-dark-700 hover:bg-dark-600 text-dark-200 hover:text-dark-50 rounded text-xs font-medium transition-colors"
                          >
                            {credentialsId === db.id ? "Hide" : "Connect"}
                          </button>
                          <button aria-label="Delete database"
                            onClick={() => setDeleteTargetDb(db)}
                            className="p-1.5 text-dark-400 hover:text-danger-400 transition-colors"
                            title="Delete database"
                          >
                            <svg className="w-4 h-4" fill="none" viewBox="0 0 24 24" stroke="currentColor">
                              <path strokeLinecap="round" strokeLinejoin="round" strokeWidth={1.5} d="m14.74 9-.346 9m-4.788 0L9.26 9m9.968-3.21c.342.052.682.107 1.022.166m-1.022-.165L18.16 19.673a2.25 2.25 0 0 1-2.244 2.077H8.084a2.25 2.25 0 0 1-2.244-2.077L4.772 5.79m14.456 0a48.108 48.108 0 0 0-3.478-.397m-12 .562c.34-.059.68-.114 1.022-.165m0 0a48.11 48.11 0 0 1 3.478-.397m7.5 0v-.916c0-1.18-.91-2.164-2.09-2.201a51.964 51.964 0 0 0-3.32 0c-1.18.037-2.09 1.022-2.09 2.201v.916m7.5 0a48.667 48.667 0 0 0-7.5 0" />
                            </svg>
                          </button>
                        </div>
                      </div>
                    ))}
                  </div>
                  {remaining > 0 && (
                    <button
                      onClick={() => setDisplayCount((c) => c + 25)}
                      className="w-full mt-4 py-2 text-sm text-dark-300 hover:text-dark-100 bg-dark-800 rounded-lg border border-dark-600 hover:bg-dark-700/30 transition-colors"
                    >
                      Show more ({remaining} remaining)
                    </button>
                  )}
                </>
              );
            }

            return (
              <div className="bg-dark-800 rounded-lg border border-dark-500 overflow-x-auto">
                <table className="w-full">
                  <thead>
                    <tr className="border-b border-dark-500 bg-dark-900">
                      <th scope="col" className="text-left text-xs font-medium text-dark-200 uppercase tracking-widest font-mono px-5 py-3">
                        Name
                      </th>
                      <th scope="col" className="text-left text-xs font-medium text-dark-200 uppercase tracking-widest font-mono px-5 py-3">
                        Engine
                      </th>
                      <th scope="col" className="text-left text-xs font-medium text-dark-200 uppercase tracking-widest font-mono px-5 py-3 hidden md:table-cell">
                        Owner
                      </th>
                      <th scope="col" className="text-left text-xs font-medium text-dark-200 uppercase tracking-widest font-mono px-5 py-3 hidden sm:table-cell">
                        Port
                      </th>
                      <th scope="col" className="text-left text-xs font-medium text-dark-200 uppercase tracking-widest font-mono px-5 py-3 hidden sm:table-cell">
                        Size
                      </th>
                      <th scope="col" className="text-left text-xs font-medium text-dark-200 uppercase tracking-widest font-mono px-5 py-3 hidden lg:table-cell">
                        Created
                      </th>
                      <th scope="col" className="text-right text-xs font-medium text-dark-200 uppercase tracking-widest font-mono px-5 py-3">
                        Actions
                      </th>
                    </tr>
                  </thead>
                  <tbody className="divide-y divide-dark-600">
                    {displayed.map((db) => (
                      <tr key={db.id} className="hover:bg-dark-700/30 transition-colors">
                        <td className="px-5 py-4">
                          <div className="flex items-center gap-2.5">
                            <span className="p-1.5 bg-dark-700 rounded text-rust-400">
                              <svg className="w-4 h-4" fill="none" viewBox="0 0 24 24" stroke="currentColor">
                                <path strokeLinecap="round" strokeLinejoin="round" strokeWidth={2} d="M4 7v10c0 2 1.5 3 3.5 3s3.5-1 3.5-3V7M4 7c0-2 1.5-3 3.5-3s3.5 1 3.5 3M4 7c0 2 1.5 3 3.5 3s3.5-1 3.5-3m7-3v10c0 2 1.5 3 3.5 3s3.5-1 3.5-3V4m0 0c0-2 1.5-3 3.5-3s3.5 1 3.5 3m0 0c0 2 1.5 3 3.5 3s3.5-1 3.5-3" />
                              </svg>
                            </span>
                            <button
                              onClick={() => setManageDb({ db, tab: "browse" })}
                              className="text-sm font-semibold text-dark-50 hover:text-rust-400 font-mono transition-colors text-left cursor-pointer"
                              title="Click to open in Database Browser"
                            >
                              {db.name}
                            </button>
                          </div>
                        </td>
                        <td className="px-5 py-4 text-xs font-mono text-dark-200">
                          <span className="px-2 py-0.5 rounded bg-dark-700 text-dark-200">
                            {engineLabels[db.engine] || db.engine}
                          </span>
                        </td>
                        <td className="px-5 py-4 text-xs text-dark-200 hidden md:table-cell font-mono">
                          {!db.stack_id && db.site_id && sites.some((s) => s.id === db.site_id) ? (
                            <Link
                              to={`/sites/${db.site_id}`}
                              className="text-rust-400 hover:text-rust-300 hover:underline transition-colors"
                            >
                              {getSiteDomain(db.site_id)}
                            </Link>
                          ) : (
                            getOwnerLabel(db)
                          )}
                        </td>
                        <td className="px-5 py-4 text-xs text-dark-200 font-mono hidden sm:table-cell">
                          {db.port || "\u2014"}
                        </td>
                        <td className="px-5 py-4 text-xs font-mono text-dark-200 hidden sm:table-cell">
                          {(dbSizes[db.id] ?? dbSizes[db.name]) !== undefined ? formatBytes(dbSizes[db.id] ?? dbSizes[db.name]) : "—"}
                        </td>
                        <td className="px-5 py-4 text-xs text-dark-200 hidden lg:table-cell">
                          {formatDate(db.created_at)}
                        </td>
                        <td className="px-5 py-4 text-right">
                          <div className="flex items-center justify-end gap-2 relative">
                            {/* Primary Action: Manage Button */}
                            <button
                              onClick={() => setManageDb({ db, tab: "browse" })}
                              className="px-3 py-1.5 rounded-lg text-xs font-medium bg-rust-500 hover:bg-rust-600 text-white transition-colors flex items-center gap-1 shadow-sm"
                            >
                              Manage
                            </button>

                            {/* Secondary Action: Connect Button */}
                            <button
                              onClick={() => toggleCredentials(db.id)}
                              className={`px-2.5 py-1.5 rounded-lg text-xs font-medium transition-colors ${
                                credentialsId === db.id
                                  ? "bg-rust-500/15 text-rust-400"
                                  : "bg-dark-700 text-dark-200 hover:bg-dark-600"
                              }`}
                            >
                              {credentialsId === db.id ? "Hide" : "Connect"}
                            </button>

                            {/* Secondary Action: More Menu */}
                            <div className="relative">
                              <button aria-label="More options"
                                onClick={() => setActiveMenuDbId(activeMenuDbId === db.id ? null : db.id)}
                                className="p-1.5 rounded-lg bg-dark-700 hover:bg-dark-600 text-dark-200 hover:text-dark-50 transition-colors"
                                title="More options"
                              >
                                <svg className="w-4 h-4" fill="none" viewBox="0 0 24 24" stroke="currentColor">
                                  <path strokeLinecap="round" strokeLinejoin="round" strokeWidth={2} d="M12 5v.01M12 12v.01M12 19v.01M12 6a1 1 0 110-2 1 1 0 010 2zm0 7a1 1 0 110-2 1 1 0 010 2zm0 7a1 1 0 110-2 1 1 0 010 2z" />
                                </svg>
                              </button>

                              {activeMenuDbId === db.id && (
                                <div className="absolute right-0 top-8 z-30 w-44 bg-dark-900 border border-dark-600 rounded-lg shadow-xl py-1 text-xs text-left">
                                  <button
                                    onClick={() => { setActiveMenuDbId(null); setManageDb({ db, tab: "sql" }); }}
                                    className="w-full px-3 py-2 text-dark-200 hover:text-dark-50 hover:bg-dark-800 text-left flex items-center gap-2"
                                  >
                                    SQL Console
                                  </button>
                                  <button
                                    onClick={() => { setActiveMenuDbId(null); setManageDb({ db, tab: "structure" }); }}
                                    className="w-full px-3 py-2 text-dark-200 hover:text-dark-50 hover:bg-dark-800 text-left flex items-center gap-2"
                                  >
                                    Table Structure
                                  </button>
                                  {(desktop || isAdmin) && (
                                    <button
                                      onClick={() => { setActiveMenuDbId(null); setManageDb({ db, tab: "import" }); }}
                                      className="w-full px-3 py-2 text-dark-200 hover:text-dark-50 hover:bg-dark-800 text-left flex items-center gap-2"
                                    >
                                      Import / Export
                                    </button>
                                  )}
                                  <button
                                    onClick={() => { setActiveMenuDbId(null); setManageDb({ db, tab: "maintenance" }); }}
                                    className="w-full px-3 py-2 text-rust-400 hover:text-rust-300 hover:bg-dark-800 text-left flex items-center gap-2 font-medium"
                                  >
                                    Optimize &amp; Clean
                                  </button>
                                  {db.engine !== "sqlite" && (
                                    <button
                                      onClick={() => { setActiveMenuDbId(null); handleResetPassword(db.id); }}
                                      disabled={resettingPw === db.id}
                                      className="w-full px-3 py-2 text-dark-200 hover:text-dark-50 hover:bg-dark-800 text-left flex items-center gap-2"
                                    >
                                      Reset Password
                                    </button>
                                  )}
                                  <div className="border-t border-dark-700/60 my-1" />
                                  <button
                                    onClick={() => { setActiveMenuDbId(null); setDeleteTargetDb(db); }}
                                    className="w-full px-3 py-2 text-danger-400 hover:bg-danger-500/10 text-left flex items-center gap-2 font-medium"
                                  >
                                    Delete Database
                                  </button>
                                </div>
                              )}
                            </div>
                          </div>
                        </td>
                      </tr>
                    ))}
                  </tbody>
                </table>
                {remaining > 0 && (
                  <button
                    onClick={() => setDisplayCount((c) => c + 25)}
                    className="w-full py-2 text-sm text-dark-300 hover:text-dark-100 border-t border-dark-600 hover:bg-dark-700/30 transition-colors"
                  >
                    Show more ({remaining} remaining)
                  </button>
                )}
              </div>
            );
          })()}

          {/* Password reset success */}
          {pwResetSuccess && (
            <div className="mt-4 bg-dark-800 rounded-lg border border-accent-500/30 p-4">
              <div className="flex items-center justify-between mb-2">
                <h3 className="text-xs font-medium text-accent-400 uppercase font-mono tracking-widest">
                  Password Reset Successful
                </h3>
                <button
                  onClick={() => setPwResetSuccess(null)}
                  className="text-dark-400 hover:text-dark-200 text-sm"
                  aria-label="Dismiss"
                >
                  &times;
                </button>
              </div>
              <p className="text-xs text-dark-300 mb-2">Save this password now — it will not be shown again after you leave this page.</p>
              <div className="flex items-center gap-2">
                <code className="flex-1 bg-dark-900 border border-dark-500 rounded-lg px-3 py-2 text-sm font-mono text-dark-50">
                  {pwResetSuccess}
                </code>
                <button
                  onClick={() => copyToClipboard(pwResetSuccess, "new_password")}
                  className="shrink-0 px-3 py-2 bg-dark-700 text-dark-200 rounded-lg text-xs hover:bg-dark-600 transition-colors"
                >
                  {copied === "new_password" ? "Copied!" : "Copy"}
                </button>
              </div>
            </div>
          )}

          {/* Credentials panel */}
          {credentialsId && (
            <div className="mt-4 bg-dark-800 rounded-lg border border-dark-500 p-5">
              {credentialsLoading ? (
                <div className="space-y-3 py-2" aria-label="Loading credentials">
                  <div className="h-5 w-40 bg-dark-700/60 rounded animate-pulse" />
                  <div className="h-10 bg-dark-700/60 rounded animate-pulse" />
                  <div className="h-16 bg-dark-700/60 rounded animate-pulse" />
                </div>
              ) : credentials ? (
                <div>
                  <h3 className="text-xs font-medium text-dark-300 uppercase font-mono tracking-widest mb-4">
                    Connection Details
                  </h3>

                  {/* Connection string */}
                  <div className="mb-4">
                    <label className="block text-xs font-medium text-dark-200 mb-1">
                      Connection String
                    </label>
                    <div className="flex items-center gap-2">
                      <code className="flex-1 bg-dark-900 border border-dark-500 rounded-lg px-3 py-2 text-xs font-mono text-dark-100 overflow-x-auto">
                        {credentials.connection_string}
                      </code>
                      <button
                        onClick={() =>
                          copyToClipboard(credentials.connection_string, "connection_string")
                        }
                        className="shrink-0 px-3 py-2 bg-dark-700 text-dark-200 rounded-lg text-xs hover:bg-dark-600 transition-colors"
                      >
                        {copied === "connection_string" ? "Copied!" : "Copy"}
                      </button>
                    </div>
                  </div>

                  {/* Individual fields.
                      Two of these carry a `hint`, because two of them are the reason
                      this panel generates support questions. A managed database is
                      published on the host's loopback only and sits on a bridge with
                      container-to-container traffic switched off — so "Host" does not
                      work from inside a container, and "Internal Host" is a container
                      NAME rather than a hostname anything can resolve. Stating that
                      here is the whole fix: the field was inviting a connection
                      attempt that cannot succeed, and then saying nothing when it
                      failed. GitHub #107. */}
                  <div className="grid grid-cols-2 md:grid-cols-3 gap-3">
                    {[
                      { label: "Host", value: credentials.host, key: "host",
                        hint: "From a shell on this server. The port is published on the host's loopback only, so this will not work from inside another container or from off-box." },
                      { label: "Port", value: String(credentials.port), key: "port" },
                      { label: "Database", value: credentials.database, key: "database" },
                      { label: "Username", value: credentials.username, key: "username" },
                      { label: "Password", value: credentials.password, key: "password" },
                      { label: "Internal Host", value: credentials.internal_host, key: "internal_host",
                        hint: "The Docker container's name — for docker exec, docker logs and the CLI. It is not a hostname you can connect to." },
                    ].map((field: { label: string; value: string; key: string; hint?: string }) => (
                      <div key={field.key}>
                        <label className="block text-xs font-medium text-dark-200 mb-1">
                          {field.label}
                        </label>
                        <div className="flex items-center gap-1">
                          <code className="flex-1 bg-dark-900 border border-dark-500 rounded px-2 py-1.5 text-xs font-mono text-dark-100 truncate">
                            {field.key === "password" ? "\u2022\u2022\u2022\u2022\u2022\u2022\u2022\u2022" : field.value}
                          </code>
                          <button
                            type="button"
                            onClick={() => copyToClipboard(field.value, field.key)}
                            className="shrink-0 p-1.5 text-dark-300 hover:text-dark-200"
                            title={`Copy ${field.label}`}
                            aria-label={`Copy ${field.label}`}
                          >
                            {copied === field.key ? (
                              <svg className="w-3.5 h-3.5 text-rust-500" fill="none" viewBox="0 0 24 24" stroke="currentColor" strokeWidth={2}>
                                <path strokeLinecap="round" strokeLinejoin="round" d="M4.5 12.75l6 6 9-13.5" />
                              </svg>
                            ) : (
                              <svg className="w-3.5 h-3.5" fill="none" viewBox="0 0 24 24" stroke="currentColor" strokeWidth={2}>
                                <path strokeLinecap="round" strokeLinejoin="round" d="M15.666 3.888A2.25 2.25 0 0 0 13.5 2.25h-3c-1.03 0-1.9.693-2.166 1.638m7.332 0c.055.194.084.4.084.612v0a.75.75 0 0 1-.75.75H9.75a.75.75 0 0 1-.75-.75v0c0-.212.03-.418.084-.612m7.332 0c.646.049 1.288.11 1.927.184 1.1.128 1.907 1.077 1.907 2.185V19.5a2.25 2.25 0 0 1-2.25 2.25H6.75A2.25 2.25 0 0 1 4.5 19.5V6.257c0-1.108.806-2.057 1.907-2.185a48.208 48.208 0 0 1 1.927-.184" />
                              </svg>
                            )}
                          </button>
                        </div>
                        {field.hint && (
                          <p className="text-xs text-dark-400 mt-1 leading-snug">{field.hint}</p>
                        )}
                      </div>
                    ))}
                  </div>
                </div>
              ) : null}
            </div>
          )}
        </div>
      ) : null}
      {/* Database Deletion Consequence Dialog */}
      {deleteTargetDb && (
        <ConfirmDialog
          title={`Delete Database: ${deleteTargetDb.name}`}
          label={`Are you sure you want to permanently delete database "${deleteTargetDb.name}"?`}
          consequences={
            desktop
              ? [
                  `Permanently drops local database "${deleteTargetDb.name}"`,
                  "All tables, schemas, stored records, and credentials will be irreversibly erased",
                  "Any local sites or apps connected to this database will immediately experience connection errors",
                ]
              : [
                  `Permanently drops database "${deleteTargetDb.name}" and removes its underlying container`,
                  "All tables, schemas, stored records, and credentials will be irreversibly erased",
                  "Any websites, APIs, or Docker apps connected to this database will immediately experience connection errors",
                  "Saved backups in /var/backups will no longer be linked to an active database container"
                ]
          }
          confirmLabel="Permanently Delete Database"
          tone="danger"
          onConfirm={() => {
            const id = deleteTargetDb.id;
            setDeleteTargetDb(null);
            handleDelete(id);
          }}
          onCancel={() => setDeleteTargetDb(null)}
        />
      )}
      {showCleanupModal && (
        <Suspense fallback={null}>
          <DatabaseCleanupModal
            onClose={() => setShowCleanupModal(false)}
            onCompleted={() => {
              fetchData();
            }}
          />
        </Suspense>
      )}
      </div>
    </div>
  );
}
