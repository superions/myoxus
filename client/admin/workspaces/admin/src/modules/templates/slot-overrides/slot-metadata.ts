/**
 * Localized display helpers, status badges, and file-type mappings shared
 * across Mail (`UT10-07`) and Standard HTML (`UT10-08`) sparse template slot
 * override screens.
 */
import { TemplateSlotStatus } from "@myoxus/graphql";
import type { useI18n } from "@myoxus/i18n";

export type SlotBadgeTone = "neutral" | "info" | "warning";

export function slotStatusBadgeTone(status: TemplateSlotStatus): SlotBadgeTone {
  switch (status) {
    case TemplateSlotStatus.OVERRIDDEN:
      return "info";
    case TemplateSlotStatus.INCOMPATIBLE:
      return "warning";
    case TemplateSlotStatus.SYSTEM:
    default:
      return "neutral";
  }
}

export function slotStatusLabel(
  i18n: ReturnType<typeof useI18n>,
  status: TemplateSlotStatus,
): string {
  switch (status) {
    case TemplateSlotStatus.OVERRIDDEN:
      return i18n.t("admin.templates.slots.status.overridden");
    case TemplateSlotStatus.INCOMPATIBLE:
      return i18n.t("admin.templates.status.incompatible");
    case TemplateSlotStatus.SYSTEM:
    default:
      return i18n.t("admin.pdf-export.source.system");
  }
}

export function slotGroupLabel(
  i18n: ReturnType<typeof useI18n>,
  group: string,
): string {
  switch (group) {
    case "layout":
      return i18n.t("admin.templates.slots.group.layout");
    case "copy":
      return i18n.t("admin.templates.slots.group.copy");
    case "template":
      return i18n.t("admin.templates.slots.group.template");
    case "page":
      return i18n.t("admin.templates.slots.group.page");
    case "stylesheet":
      return i18n.t("admin.templates.slots.group.stylesheet");
    case "social_card":
      return i18n.t("admin.templates.slots.group.social-card");
    case "i18n":
      return i18n.t("admin.templates.slots.group.i18n");
    default:
      return group;
  }
}

function localizedMailTemplateTitle(
  i18n: ReturnType<typeof useI18n>,
  slug: string,
): string | null {
  switch (slug) {
    case "calendar-cancellation":
      return i18n.t("admin.templates.slots.title.mail.calendar-cancellation");
    case "calendar-invitation":
      return i18n.t("admin.templates.slots.title.mail.calendar-invitation");
    case "calendar-reminder":
      return i18n.t("admin.templates.slots.title.mail.calendar-reminder");
    case "calendar-update":
      return i18n.t("admin.templates.slots.title.mail.calendar-update");
    case "change-email":
      return i18n.t("admin.templates.slots.title.mail.change-email");
    case "comment-mention":
      return i18n.t("admin.templates.slots.title.mail.comment-mention");
    case "comment-reply":
      return i18n.t("admin.templates.slots.title.mail.comment-reply");
    case "database-row-assigned":
      return i18n.t("admin.templates.slots.title.mail.database-row-assigned");
    case "database-row-reminder":
      return i18n.t("admin.templates.slots.title.mail.database-row-reminder");
    case "doc-shared":
      return i18n.t("admin.templates.slots.title.mail.doc-shared");
    case "document-review-approved":
      return i18n.t(
        "admin.templates.slots.title.mail.document-review-approved",
      );
    case "document-review-attention-required":
      return i18n.t(
        "admin.templates.slots.title.mail.document-review-attention-required",
      );
    case "document-review-changes-requested":
      return i18n.t(
        "admin.templates.slots.title.mail.document-review-changes-requested",
      );
    case "document-review-reminder":
      return i18n.t(
        "admin.templates.slots.title.mail.document-review-reminder",
      );
    case "document-review-requested":
      return i18n.t(
        "admin.templates.slots.title.mail.document-review-requested",
      );
    case "general-notification":
      return i18n.t("admin.templates.slots.title.mail.general-notification");
    case "invitation-accepted":
      return i18n.t("admin.templates.slots.title.mail.invitation-accepted");
    case "invitation-review-approved":
      return i18n.t(
        "admin.templates.slots.title.mail.invitation-review-approved",
      );
    case "invitation-review-declined":
      return i18n.t(
        "admin.templates.slots.title.mail.invitation-review-declined",
      );
    case "invitation-review-request":
      return i18n.t(
        "admin.templates.slots.title.mail.invitation-review-request",
      );
    case "mcp-api-key-created":
      return i18n.t("admin.templates.slots.title.mail.mcp-api-key-created");
    case "member-added":
      return i18n.t("admin.templates.slots.title.mail.member-added");
    case "member-removed":
      return i18n.t("admin.templates.slots.title.mail.member-removed");
    case "password-reset":
      return i18n.t("admin.templates.slots.title.mail.password-reset");
    case "role-changed":
      return i18n.t("admin.templates.slots.title.mail.role-changed");
    case "set-password":
      return i18n.t("admin.templates.slots.title.mail.set-password");
    case "sign-in":
      return i18n.t("admin.templates.slots.title.mail.sign-in");
    case "smtp-test":
      return i18n.t("admin.templates.slots.title.mail.smtp-test");
    case "verify-email":
      return i18n.t("admin.templates.slots.title.mail.verify-email");
    case "welcome":
      return i18n.t("admin.templates.slots.title.mail.welcome");
    case "workspace-invitation":
      return i18n.t("admin.templates.slots.title.mail.workspace-invitation");
    default:
      return null;
  }
}

/**
 * Produce a localized display label for every canonical Mail and Standard HTML
 * editable slot, falling back to `slotPath` only for unknown future slugs.
 */
export function slotDisplayTitle(
  i18n: ReturnType<typeof useI18n>,
  slotPath: string,
): string {
  if (slotPath === "_layout.html") {
    return i18n.t("admin.templates.slots.group.layout");
  }
  if (slotPath === "assets/public.css") {
    return i18n.t("admin.templates.slots.group.stylesheet");
  }
  if (slotPath === "social_card.svg.tera") {
    return i18n.t("admin.templates.slots.group.social-card");
  }
  if (slotPath === "public_page.html.tera") {
    return i18n.t("admin.templates.slots.title.public-page");
  }
  if (slotPath === "workspace_page.html.tera") {
    return i18n.t("admin.templates.slots.title.workspace-page");
  }
  if (slotPath === "private_page.html.tera") {
    return i18n.t("admin.templates.slots.title.private-page");
  }
  if (slotPath === "rsvp_page.html.tera") {
    return i18n.t("admin.templates.slots.title.rsvp-page");
  }
  if (slotPath.startsWith("i18n/") && slotPath.endsWith(".json")) {
    const lang = slotPath.slice("i18n/".length, -".json".length).toUpperCase();
    return `${i18n.t("admin.templates.slots.group.i18n")} (${lang})`;
  }
  const slashIndex = slotPath.indexOf("/");
  const filePart = slashIndex >= 0 ? slotPath.slice(slashIndex + 1) : slotPath;
  if (filePart === "_copy.json") {
    return i18n.t("admin.templates.slots.group.copy");
  }
  const stripped = filePart
    .replace(/\.html\.tera$/, "")
    .replace(/\.svg\.tera$/, "")
    .replace(/\.html$/, "")
    .replace(/\.json$/, "");
  return localizedMailTemplateTitle(i18n, stripped) ?? slotPath;
}

export function slotFileAccept(slotPath: string): string {
  if (slotPath.endsWith(".json")) return ".json,application/json,text/plain";
  if (slotPath.endsWith(".css")) return ".css,text/css,text/plain";
  if (slotPath.endsWith(".svg.tera") || slotPath.endsWith(".svg")) {
    return ".svg,.tera,image/svg+xml,text/plain";
  }
  return ".html,.htm,.tera,text/html,text/plain";
}

/**
 * Wrap SVG previews into a minimal self-contained HTML document so `<iframe sandbox="" srcDoc={...} />`
 * displays them centered and crisp in both Light and Dark themes.
 */
export function buildSandboxedPreviewSrcDoc(
  html: string,
  contentType?: string | null,
): string {
  if (contentType && contentType.toLowerCase().includes("image/svg+xml")) {
    return [
      "<!doctype html>",
      '<html><head><meta charset="utf-8" /><style>',
      "html,body{margin:0;padding:1rem;min-height:100%;box-sizing:border-box;display:flex;align-items:center;justify-content:center;background:#ffffff;}",
      "svg{max-width:100%;height:auto;display:block;}",
      "</style></head><body>",
      html,
      "</body></html>",
    ].join("");
  }
  return html;
}
