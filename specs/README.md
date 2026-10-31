# Edda specifications

The [architectural boundary specification](architecture/SPEC.md) is the entry point and records confirmed decisions, proposed component names, dependency rules and remaining questions.

| Component | Contract |
|---|---|
| Domain | [SPEC.md](domain/SPEC.md) |
| Catalog | [SPEC.md](catalog/SPEC.md) |
| Sources | [SPEC.md](sources/SPEC.md) |
| Ingestion | [SPEC.md](ingestion/SPEC.md) |
| Cache | [SPEC.md](cache/SPEC.md) |
| Journal transport | [SPEC.md](journal-transport/SPEC.md) |
| Journal | [SPEC.md](journal/SPEC.md) |
| Commander | [SPEC.md](commander/SPEC.md) |
| Exploration | [SPEC.md](exploration/SPEC.md) |
| Events | [SPEC.md](events/SPEC.md) |
| Search | [SPEC.md](search/SPEC.md) |
| Mcp | [SPEC.md](mcp/SPEC.md) |
| Runtime | [SPEC.md](runtime/SPEC.md) |

These contracts include implemented prototypes and remaining work. Journal
transport, collector, private state, regional preparation, catalog integrity,
retained source coverage, guarded retention ports and local MCP material/context
queries are implemented. Bounded prepared-source jobs now include source waits,
fenced leases and atomic catalog/checkpoint recovery. Bounded Broad streaming,
closed importer merge privileges, opt-in reservation renewal, private SQL API
scope and quarantined backup/rebind now have isolated acceptance. Full-source
scale, representative resource pressure, remote transport and deployment
hardening remain unfinished.
Restricted cache roles/composition, audited interest-generation adoption,
numeric filters and generation-fenced pagination, coarse-interest priority,
guarded rehydration and controller/importer recovery now have isolated tests. The
current checklist is in [the session handoff](../docs/SESSION-HANDOFF.md).
The original [v0.3 technical specification](../elite-dangerous-mcp-technical-spec.md)
remains historical input; this tree supersedes its conflicting initial scope
and boundaries.

The private [exploration component](exploration/SPEC.md) has a biology/DSS rule. The [event hub and separate client](events/SPEC.md) add ordinary journal confirmations and opt-in Mac speech.
