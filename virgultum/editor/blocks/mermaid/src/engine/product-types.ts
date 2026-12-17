import type { MermaidDiagramType } from "./diagram-types.js";

export const MERMAID_PRODUCT_DIAGRAM_TYPES = [
  "architecture",
  "block",
  "c4",
  "classDiagram",
  "classDiagram-v2",
  "erDiagram",
  "flowchart",
  "flowchart-elk",
  "gantt",
  "gitGraph",
  "journey",
  "kanban",
  "mindmap",
  "packet",
  "pie",
  "quadrantChart",
  "radar",
  "requirementDiagram",
  "sankey",
  "sequenceDiagram",
  "stateDiagram",
  "stateDiagram-v2",
  "timeline",
  "treemap",
  "xychart",
] as const satisfies ReadonlyArray<Exclude<MermaidDiagramType, "unknown">>;

export type MermaidProductDiagramType =
  (typeof MERMAID_PRODUCT_DIAGRAM_TYPES)[number];

export const MERMAID_PRODUCT_CATEGORY_IDS = [
  "processes",
  "software",
  "planning",
  "data",
] as const;
export type MermaidProductCategory =
  (typeof MERMAID_PRODUCT_CATEGORY_IDS)[number];

export type MermaidProductDiagramSpec = {
  readonly blankSource: string;
  readonly diagramType: MermaidProductDiagramType;
  readonly category: MermaidProductCategory;
  readonly docUrl: string;
  readonly label: string;
  readonly templateId: string;
  readonly templateSource: string;
};

export type MermaidExampleTemplatePackEntry = {
  readonly category: MermaidProductCategory;
  readonly diagramType: MermaidProductDiagramType;
  readonly id: string;
  readonly label: string;
  readonly source: string;
};

export type MermaidProductFamilyId =
  | "architecture"
  | "c4"
  | "block"
  | "flowchart"
  | "gitgraph"
  | "gantt"
  | "requirement"
  | "mindmap"
  | "pie"
  | "kanban"
  | "journey"
  | "quadrant"
  | "packet"
  | "radar"
  | "sankey"
  | "treemap"
  | "timeline"
  | "class"
  | "er"
  | "sequence"
  | "state"
  | "xy";

export const MERMAID_PRODUCT_DIAGRAM_SPECS = [
  {
    diagramType: "c4",
    category: "software",
    docUrl: "https://mermaid.js.org/syntax/c4.html",
    label: "C4",
    templateId: "c4-basic",
    blankSource: "C4Context\n",
    templateSource:
      'C4Context\n  Person(user, "User")\n  System(myoxus, "Myoxus")\n  Rel(user, myoxus, "Uses")',
  },
  {
    diagramType: "architecture",
    category: "software",
    docUrl: "https://mermaid.js.org/syntax/architecture.html",
    label: "Architecture",
    templateId: "architecture-basic",
    blankSource: "architecture-beta\n",
    templateSource:
      "architecture-beta\n  group web(cloud)[Web]\n  service app(server)[App] in web\n  service db(database)[DB] in web\n  app:R --> L:db",
  },
  {
    diagramType: "block",
    category: "planning",
    docUrl: "https://mermaid.js.org/syntax/block.html",
    label: "Block",
    templateId: "block-basic",
    blankSource: "block-beta\n  columns 3\n",
    templateSource: "block-beta\n  A --> B\n  B --> C",
  },
  {
    diagramType: "flowchart",
    category: "processes",
    docUrl: "https://mermaid.js.org/syntax/flowchart.html",
    label: "Flowchart",
    templateId: "flowchart-basic",
    blankSource: "flowchart TD\n",
    templateSource:
      "flowchart TD\n  A[Start] --> B{Decision}\n  B -->|Yes| C[Done]\n  B -->|No| D[Retry]",
  },
  {
    diagramType: "flowchart-elk",
    category: "processes",
    docUrl: "https://mermaid.js.org/syntax/flowchart.html",
    label: "Flowchart ELK",
    templateId: "flowchart-elk-basic",
    blankSource: "flowchart-elk TD\n",
    templateSource:
      "flowchart-elk TD\n  A[Start] --> B{Decision}\n  B -->|Yes| C[Done]\n  B -->|No| D[Retry]",
  },
  {
    diagramType: "erDiagram",
    category: "software",
    docUrl: "https://mermaid.js.org/syntax/entityRelationshipDiagram.html",
    label: "ER",
    templateId: "er-basic",
    blankSource: "erDiagram\n",
    templateSource:
      "erDiagram\n  CUSTOMER ||--o{ ORDER : places\n  CUSTOMER {\n    string id\n    string name\n  }\n  ORDER {\n    string id\n  }",
  },
  {
    diagramType: "gantt",
    category: "planning",
    docUrl: "https://mermaid.js.org/syntax/gantt.html",
    label: "Gantt",
    templateId: "gantt-basic",
    blankSource: "gantt\n  dateFormat YYYY-MM-DD\n",
    templateSource:
      "gantt\n  title Build Plan\n  dateFormat YYYY-MM-DD\n  section Work\n  Design :a1, 2026-01-01, 3d\n  Build :after a1, 5d",
  },
  {
    diagramType: "gitGraph",
    category: "software",
    docUrl: "https://mermaid.js.org/syntax/gitgraph.html",
    label: "Git graph",
    templateId: "gitgraph-basic",
    blankSource: "gitGraph\n",
    templateSource:
      'gitGraph\n  commit id:"Initial"\n  branch feature\n  checkout feature\n  commit id:"Feature"',
  },
  {
    diagramType: "journey",
    category: "processes",
    docUrl: "https://mermaid.js.org/syntax/userJourney.html",
    label: "Journey",
    templateId: "journey-basic",
    blankSource: "journey\n",
    templateSource:
      "journey\n  title User Journey\n  section Start\n    Open workspace: 5: User\n    Create diagram: 4: User",
  },
  {
    diagramType: "kanban",
    category: "planning",
    docUrl: "https://mermaid.js.org/syntax/kanban.html",
    label: "Kanban",
    templateId: "kanban-basic",
    blankSource: "kanban\n",
    templateSource:
      "kanban\n  todo[To Do]\n    t1[Spec]\n  done[Done]\n    t2[Test]",
  },
  {
    diagramType: "mindmap",
    category: "planning",
    docUrl: "https://mermaid.js.org/syntax/mindmap.html",
    label: "Mindmap",
    templateId: "mindmap-basic",
    blankSource: "mindmap\n",
    templateSource:
      "mindmap\n  root((Myoxus))\n    Documents\n    Diagrams\n    Export",
  },
  {
    diagramType: "packet",
    category: "software",
    docUrl: "https://mermaid.js.org/syntax/packet.html",
    label: "Packet",
    templateId: "packet-basic",
    blankSource: "packet\n",
    templateSource: 'packet\n  0-3: "Version"\n  4-7: "IHL"\n  8-15: "Length"',
  },
  {
    diagramType: "pie",
    category: "data",
    docUrl: "https://mermaid.js.org/syntax/pie.html",
    label: "Pie",
    templateId: "pie-basic",
    blankSource: "pie showData\n",
    templateSource:
      'pie showData\n  title Share\n  "A" : 45\n  "B" : 30\n  "C" : 25',
  },
  {
    diagramType: "quadrantChart",
    category: "data",
    docUrl: "https://mermaid.js.org/syntax/quadrantChart.html",
    label: "Quadrant",
    templateId: "quadrant-basic",
    blankSource: "quadrantChart\n",
    templateSource:
      "quadrantChart\n  title Priority\n  x-axis Low impact --> High impact\n  y-axis Low effort --> High effort\n  Project A : [0.8, 0.3]",
  },
  {
    diagramType: "radar",
    category: "data",
    docUrl: "https://mermaid.js.org/syntax/radar.html",
    label: "Radar",
    templateId: "radar-basic",
    blankSource: "radar-beta\n",
    templateSource:
      "radar-beta\n  axis Speed, Quality, Cost\n  curve Alpha {3,4,2}",
  },
  {
    diagramType: "requirementDiagram",
    category: "software",
    docUrl: "https://mermaid.js.org/syntax/requirementDiagram.html",
    label: "Requirement",
    templateId: "requirement-basic",
    blankSource: "requirementDiagram\n",
    templateSource:
      "requirementDiagram\n  requirement req1 {\n    id: 1\n    text: User can export\n    risk: medium\n  }",
  },
  {
    diagramType: "sankey",
    category: "data",
    docUrl: "https://mermaid.js.org/syntax/sankey.html",
    label: "Sankey",
    templateId: "sankey-basic",
    blankSource: "sankey\n",
    templateSource: "sankey\n  Source, Process, 10\n  Process, Output, 8",
  },
  {
    diagramType: "sequenceDiagram",
    category: "processes",
    docUrl: "https://mermaid.js.org/syntax/sequenceDiagram.html",
    label: "Sequence",
    templateId: "sequence-basic",
    blankSource: "sequenceDiagram\n",
    templateSource:
      "sequenceDiagram\n  participant User\n  participant Myoxus\n  User->>Myoxus: Request\n  Myoxus-->>User: Response",
  },
  {
    diagramType: "stateDiagram-v2",
    category: "processes",
    docUrl: "https://mermaid.js.org/syntax/stateDiagram.html",
    label: "State",
    templateId: "state-basic",
    blankSource: "stateDiagram-v2\n",
    templateSource:
      "stateDiagram-v2\n  [*] --> Idle\n  Idle --> Active\n  Active --> [*]",
  },
  {
    diagramType: "stateDiagram",
    category: "processes",
    docUrl: "https://mermaid.js.org/syntax/stateDiagram.html",
    label: "State legacy",
    templateId: "state-legacy-basic",
    blankSource: "stateDiagram\n",
    templateSource:
      "stateDiagram\n  [*] --> Idle\n  Idle --> Active\n  Active --> [*]",
  },
  {
    diagramType: "timeline",
    category: "planning",
    docUrl: "https://mermaid.js.org/syntax/timeline.html",
    label: "Timeline",
    templateId: "timeline-basic",
    blankSource: "timeline\n",
    templateSource:
      "timeline\n  title Roadmap\n  2026 : Mermaid complete\n  2027 : Export polish",
  },
  {
    diagramType: "treemap",
    category: "data",
    docUrl: "https://mermaid.js.org/syntax/treemap.html",
    label: "Treemap",
    templateId: "treemap-basic",
    blankSource: "treemap-beta\n",
    templateSource: 'treemap-beta\n"Root"\n  "A": 40\n  "B": 60',
  },
  {
    diagramType: "xychart",
    category: "data",
    docUrl: "https://mermaid.js.org/syntax/xyChart.html",
    label: "XY chart",
    templateId: "xychart-basic",
    blankSource: "xychart-beta\n",
    templateSource:
      'xychart-beta\ntitle "Revenue"\nx-axis [Jan, Feb]\ny-axis "USD" 0 --> 10\nbar [4, 8]',
  },
  {
    diagramType: "classDiagram",
    category: "software",
    docUrl: "https://mermaid.js.org/syntax/classDiagram.html",
    label: "Class",
    templateId: "class-basic",
    blankSource: "classDiagram\n  direction TB\n",
    templateSource:
      "classDiagram\n  class Document {\n    +title\n    +diagramSource\n  }\n  Document --> MermaidDiagram",
  },
  {
    diagramType: "classDiagram-v2",
    category: "software",
    docUrl: "https://mermaid.js.org/syntax/classDiagram.html",
    label: "Class v2",
    templateId: "class-v2-basic",
    blankSource: "classDiagram-v2\n  direction TB\n",
    templateSource:
      "classDiagram-v2\n  class Document {\n    +title\n    +diagramSource\n  }\n  Document --> MermaidDiagram",
  },
] as const satisfies ReadonlyArray<MermaidProductDiagramSpec>;

/**
 * Initial source when creating a fresh diagram. Every first-class visual
 * studio (graph, planning/flow/protocol, and chart) starts blank with zero
 * pre-populated items so authors begin cleanly; rich examples live in
 * `MERMAID_EXAMPLE_TEMPLATE_PACK`.
 */
export function getMermaidInitialSource(
  diagramType: MermaidProductDiagramType,
): string {
  const spec = MERMAID_PRODUCT_DIAGRAM_SPECS.find(
    (candidate) => candidate.diagramType === diagramType,
  );
  if (!spec) {
    throw new Error(`Missing Mermaid diagram spec: ${diagramType}`);
  }
  return spec.blankSource;
}

export function getMermaidInitialSourceByTemplateId(
  templateId: string,
): string {
  const spec = MERMAID_PRODUCT_DIAGRAM_SPECS.find(
    (candidate) => candidate.templateId === templateId,
  );
  if (!spec) {
    throw new Error(`Missing Mermaid diagram template: ${templateId}`);
  }
  return spec.blankSource;
}

/**
 * Curated optional Mermaid template pack for users who explicitly want a
 * pre-populated starter diagram instead of starting from a blank canvas.
 */
export const MERMAID_EXAMPLE_TEMPLATE_PACK: ReadonlyArray<MermaidExampleTemplatePackEntry> =
  [
    {
      id: "flowchart-approval",
      diagramType: "flowchart",
      category: "processes",
      label: "Approval workflow",
      source:
        "flowchart TD\n  Start([Submit request]) --> Review[Review details]\n  Review --> Decision{Approved?}\n  Decision -->|Yes| Publish[Publish & notify]\n  Decision -->|No| Revise[Request changes]\n  Revise --> Review\n  Publish --> Done([Completed])",
    },
    {
      id: "flowchart-incident",
      diagramType: "flowchart",
      category: "processes",
      label: "Incident triage",
      source:
        "flowchart LR\n  Alert([Alert received]) --> Triage[Assess impact]\n  Triage --> Sev{Critical?}\n  Sev -->|Yes| Escalate[Page on-call]\n  Sev -->|No| Queue[Create ticket]\n  Escalate --> Mitigate[Apply fix]\n  Mitigate --> Review[(Write postmortem)]",
    },
    {
      id: "sequence-oauth",
      diagramType: "sequenceDiagram",
      category: "processes",
      label: "API authentication flow",
      source:
        "sequenceDiagram\n  autonumber\n  actor User as User\n  participant App as Web App\n  participant Auth as Auth Service\n  participant Api as Resource API\n  User->>App: Sign in\n  App->>Auth: Request token\n  Auth-->>App: Access token\n  App->>Api: GET /projects (Bearer)\n  Api-->>App: 200 OK\n  App-->>User: Render workspace",
    },
    {
      id: "architecture-cloud",
      diagramType: "architecture",
      category: "software",
      label: "Cloud web platform",
      source:
        "architecture-beta\n  group app(cloud)[Application]\n  group data(server)[Data Layer]\n  service api(server)[API Gateway] in app\n  service worker(server)[Worker] in app\n  service db(database)[PostgreSQL] in data\n  service storage(disk)[Object Storage] in data\n  api:B --> T:worker\n  api:R --> L:db\n  worker:R --> L:storage",
    },
    {
      id: "c4-container-web",
      diagramType: "c4",
      category: "software",
      label: "Web platform containers",
      source:
        'C4Container\n  Person(user, "Workspace User", "Collaborates on documents")\n  System_Boundary(platform, "Platform") {\n    Container(web, "Web App", "React", "Interactive workspace UI")\n    Container(api, "API Server", "Rust", "GraphQL and sync engine")\n    ContainerDb(db, "Database", "PostgreSQL", "Stores documents and metadata")\n  }\n  Rel(user, web, "Uses", "HTTPS")\n  Rel(web, api, "Calls", "GraphQL/WS")\n  Rel(api, db, "Reads/writes", "SQL")',
    },
    {
      id: "er-saas-workspace",
      diagramType: "erDiagram",
      category: "software",
      label: "Workspace data model",
      source:
        "erDiagram\n  WORKSPACE {\n    uuid id PK\n    string name\n    datetime created_at\n  }\n  DOCUMENT {\n    uuid id PK\n    uuid workspace_id FK\n    string title\n  }\n  TAG {\n    uuid id PK\n    string label\n  }\n  WORKSPACE ||--o{ DOCUMENT : contains\n  DOCUMENT }o--o{ TAG : tagged_with",
    },
    {
      id: "mindmap-product-launch",
      diagramType: "mindmap",
      category: "planning",
      label: "Product launch plan",
      source:
        "mindmap\n  root((Product Launch))\n    Engineering\n      Performance audit\n      Release build\n    Documentation\n      User guide\n      API notes\n    Rollout\n      Beta feedback\n      General availability",
    },
    {
      id: "state-order-lifecycle",
      diagramType: "stateDiagram-v2",
      category: "processes",
      label: "Order lifecycle",
      source:
        "stateDiagram-v2\n  [*] --> Draft\n  Draft --> Submitted : Submit\n  Submitted --> Approved : Approve\n  Submitted --> Rejected : Reject\n  Approved --> Fulfilled : Ship\n  Fulfilled --> [*]\n  Rejected --> [*]",
    },
    {
      id: "class-repository",
      diagramType: "classDiagram",
      category: "software",
      label: "Service & repository pattern",
      source:
        "classDiagram\n  direction LR\n  class DocumentService {\n    +getDocument(id) Document\n    +save(doc) void\n  }\n  class DocumentRepository {\n    <<interface>>\n    +findById(id) Document\n    +persist(doc) void\n  }\n  class Document {\n    +string id\n    +string title\n  }\n  DocumentService --> DocumentRepository : uses\n  DocumentRepository ..> Document : manages",
    },
    {
      id: "requirement-auth",
      diagramType: "requirementDiagram",
      category: "software",
      label: "Authentication requirements",
      source:
        'requirementDiagram\n  functionalRequirement user_auth {\n    id: "REQ-01"\n    text: "Users sign in with verified credentials"\n    risk: high\n    verifymethod: test\n  }\n  performanceRequirement auth_latency {\n    id: "REQ-02"\n    text: "Token verification completes under 150ms"\n    risk: medium\n    verifymethod: demonstration\n  }\n  element auth_service {\n    type: "Service"\n    docref: "docs/auth-service"\n  }\n  element e2e_suite {\n    type: "Test Suite"\n    docref: "tests/auth-e2e"\n  }\n  auth_service - satisfies -> user_auth\n  e2e_suite - verifies -> user_auth\n  user_auth - contains -> auth_latency',
    },
    {
      id: "block-pipeline",
      diagramType: "block",
      category: "planning",
      label: "Document processing pipeline",
      source:
        'block-beta\n  columns 3\n  ingest(["Ingest"]):1\n  validate{"Validate"}:1\n  store[("Storage")]:1\n  space:1\n  block:workers["Workers"]:2\n    columns 2\n    parse["Parse"]\n    index["Index"]\n  end\n  ingest --> validate\n  validate --> store\n  validate --> workers',
    },
    {
      id: "gitgraph-release",
      diagramType: "gitGraph",
      category: "software",
      label: "Feature & release branching",
      source:
        'gitGraph\n  commit id:"Init" tag:"v1.0"\n  branch develop\n  checkout develop\n  commit id:"Auth API"\n  branch feature/ui\n  checkout feature/ui\n  commit id:"Studio toolbar"\n  commit id:"Dark mode" type:HIGHLIGHT\n  checkout develop\n  merge feature/ui id:"Merge UI"\n  checkout main\n  merge develop id:"Release 1.1" tag:"v1.1"',
    },
    {
      id: "gantt-release",
      diagramType: "gantt",
      category: "planning",
      label: "Product release roadmap",
      source:
        "gantt\n  title Product release roadmap\n  dateFormat YYYY-MM-DD\n  section Discovery\n    Scope & requirements :done, req, 2026-04-01, 4d\n    Architecture review :active, arch, after req, 3d\n  section Delivery\n    Core implementation :crit, impl, after arch, 7d\n    Visual QA & docs :qa, after impl, 4d\n    Release launch :milestone, rel, after qa, 0d",
    },
    {
      id: "timeline-product",
      diagramType: "timeline",
      category: "planning",
      label: "Product evolution timeline",
      source:
        "timeline\n  title Product evolution\n  section Foundation\n    Q1 2026 : Core sync engine : Workspace permissions\n    Q2 2026 : Collaborative editor : Document export\n  section Expansion\n    Q3 2026 : Diagram studios : Template packs\n    Q4 2026 : Automation rules : Enterprise audit",
    },
    {
      id: "kanban-sprint",
      diagramType: "kanban",
      category: "planning",
      label: "Sprint delivery board",
      source:
        'kanban\n  backlog[Backlog]\n    k1[Audit export fidelity]@{ assigned: "Alice", priority: "Medium" }\n    k2[Draft release notes]@{ assigned: "Bobby", priority: "Low" }\n  progress[In Progress]\n    k3[Refine diagram studios]@{ assigned: "Alice", priority: "High" }\n  done[Done]\n    k4[Verify dark mode contrast]@{ assigned: "Admin", priority: "High" }',
    },
    {
      id: "journey-onboarding",
      diagramType: "journey",
      category: "processes",
      label: "Customer onboarding journey",
      source:
        "journey\n  title Customer onboarding\n  section Sign up\n    Accept team invite: 5: New member\n    Configure workspace profile: 4: New member, Admin\n  section First week\n    Import existing docs: 3: New member, Admin\n    Review first shared diagram: 5: New member, Reviewer",
    },
    {
      id: "packet-ipv4-header",
      diagramType: "packet",
      category: "software",
      label: "IPv4 packet header",
      source:
        'packet\n  title IPv4 Header\n  0-3: "Version"\n  4-7: "IHL"\n  8-15: "DSCP / ECN"\n  16-31: "Total Length"\n  32-47: "Identification"\n  48-50: "Flags"\n  51-63: "Fragment Offset"\n  64-71: "TTL"\n  72-79: "Protocol"\n  80-95: "Header Checksum"',
    },
    {
      id: "pie-revenue-mix",
      diagramType: "pie",
      category: "data",
      label: "Revenue mix by channel",
      source:
        'pie showData\n  title Revenue mix\n  "Enterprise" : 48\n  "Self-serve" : 27\n  "Partners" : 15\n  "Services" : 10',
    },
    {
      id: "quadrant-roadmap",
      diagramType: "quadrantChart",
      category: "data",
      label: "Roadmap priority matrix",
      source:
        "quadrantChart\n  title Roadmap priority\n  x-axis Low impact --> High impact\n  y-axis Low effort --> High effort\n  quadrant-1 Strategic bets\n  quadrant-2 Re-evaluate\n  quadrant-3 Fill-ins\n  quadrant-4 Quick wins\n  Search speed : [0.84, 0.28]\n  Offline sync : [0.88, 0.78]\n  Bulk export : [0.68, 0.36]\n  Custom fonts : [0.32, 0.24]\n  Legacy bridge : [0.22, 0.82]",
    },
    {
      id: "radar-platform",
      diagramType: "radar",
      category: "data",
      label: "Platform readiness score",
      source:
        'radar-beta\n  title Platform readiness\n  axis Security, Reliability, Speed, Usability, Docs\n  curve Current["Current"] {82, 76, 68, 84, 72}\n  curve Target["Target"] {95, 92, 90, 90, 88}\n  max 100\n  min 0\n  ticks 5',
    },
    {
      id: "sankey-traffic",
      diagramType: "sankey",
      category: "data",
      label: "Traffic conversion flow",
      source:
        "sankey\n  Organic, Landing, 120\n  Referral, Landing, 65\n  Paid, Landing, 45\n  Landing, Sign up, 110\n  Landing, Docs, 70\n  Landing, Bounce, 50\n  Docs, Sign up, 35\n  Sign up, Active team, 95\n  Sign up, Inactive, 50",
    },
    {
      id: "xychart-growth",
      diagramType: "xychart",
      category: "data",
      label: "Quarterly revenue & target",
      source:
        'xychart-beta\n  title "Quarterly revenue"\n  x-axis [Q1, Q2, Q3, Q4]\n  y-axis "EUR (k)" 0 --> 120\n  bar [62, 78, 94, 112]\n  line [60, 75, 90, 105]',
    },
    {
      id: "treemap-budget",
      diagramType: "treemap",
      category: "data",
      label: "Engineering budget breakdown",
      source:
        'treemap-beta\n"Engineering"\n  "Platform"\n    "Infrastructure": 180\n    "Security": 95\n    "Observability": 65\n  "Product"\n    "Core editor": 160\n    "Diagrams": 110\n    "Exports": 55\n  "Quality"\n    "Automation": 70\n    "Documentation": 45',
    },
    ...MERMAID_PRODUCT_DIAGRAM_SPECS.filter(
      (spec) =>
        spec.diagramType !== "flowchart-elk" &&
        spec.diagramType !== "stateDiagram" &&
        spec.diagramType !== "classDiagram-v2",
    ).map((spec) => ({
      id: spec.templateId,
      diagramType: spec.diagramType,
      category: spec.category,
      label: spec.label,
      source: spec.templateSource,
    })),
  ];

/*
 * Product templates are inventory, not readiness projections. Runtime and host
 * consumers derive their behavior from the registered family and GFX target.
 */
export const MERMAID_PRODUCT_TEMPLATES = MERMAID_PRODUCT_DIAGRAM_SPECS.map(
  ({ diagramType, label, templateId: id, templateSource: source }) => ({
    diagramType,
    id,
    label,
    source,
  }),
);

export function isMermaidProductDiagramType(
  diagramType: MermaidDiagramType,
): diagramType is MermaidProductDiagramType {
  return MERMAID_PRODUCT_DIAGRAM_TYPES.includes(
    diagramType as MermaidProductDiagramType,
  );
}
