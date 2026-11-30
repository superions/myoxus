// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

import type { DocCustomPropertyInfo } from "@myoxus/core/modules/db";
import { useI18n } from "@myoxus/i18n";
import {
  AccountIcon,
  AiIcon,
  AppearanceIcon,
  AttachmentIcon,
  BookmarkIcon,
  BulletedListIcon,
  CameraIcon,
  CheckBoxCheckLinearIcon,
  CloudWorkspaceIcon,
  CodeBlockIcon,
  CodeIcon,
  CollaborationIcon,
  ColorPickerIcon,
  ContactWithUsIcon,
  DarkModeIcon,
  DatabaseKanbanViewIcon,
  DatabaseListViewIcon,
  DatabaseTableViewIcon,
  DateTimeIcon,
  DeleteIcon,
  EdgelessIcon,
  EmailIcon,
  EmbedWebIcon,
  EraserIcon,
  ExportToHtmlIcon,
  ExportToMarkdownIcon,
  ExportToPdfIcon,
  ExportToPngIcon,
  ExportToSvgIcon,
  FavoriteIcon,
  FileIcon,
  FolderIcon,
  FrameIcon,
  GridIcon,
  GroupingIcon,
  HeartbreakIcon,
  ImageIcon,
  InboxIcon,
  InfoIcon,
  IssueIcon,
  JournalIcon,
  KeyboardIcon,
  LayerIcon,
  LayoutIcon,
  LightModeIcon,
  LinkedEdgelessIcon,
  LinkedPageIcon,
  LinkIcon,
  LocalDataIcon,
  LocalWorkspaceIcon,
  LockIcon,
  MemberIcon,
  MultiSelectIcon,
  NewIcon,
  NumberedListIcon,
  NumberIcon,
  OtherIcon,
  PageIcon,
  PasteIcon,
  PaymentIcon,
  PenIcon,
  PinIcon,
  PresentationIcon,
  ProgressIcon,
  PublishIcon,
  QuoteIcon,
  SaveIcon,
  ShapeIcon,
  StyleIcon,
  TagIcon,
  TagsIcon,
  TextIcon,
  TodayIcon,
  UpgradeIcon,
  UserGuideIcon,
  ViewIcon,
  ViewLayersIcon,
  NowIcon,
} from "@myoxus/icons/react";
import {
  IconButton,
  Menu,
  MenuScrollableSection,
  MenuSectionLabel,
  SimpleGrid,
} from "@myoxus/ui-facade";
import type { ComponentType, SVGProps } from "react";

import {
  isSupportedWorkspacePropertyType,
  WorkspacePropertyTypes,
} from "../workspace-property-types";

type SvgIconComponent = ComponentType<SVGProps<SVGSVGElement>>;

/** Persisted workspace custom-property icon identifiers in catalog order. */
export const WorkspacePropertyIconNames = [
  "ai",
  "email",
  "text",
  "dateTime",
  "keyboard",
  "pen",
  "account",
  "embedWeb",
  "layer",
  "pin",
  "appearance",
  "eraser",
  "layout",
  "presentation",
  "bookmark",
  "exportToHtml",
  "lightMode",
  "progress",
  "bulletedList",
  "exportToMarkdown",
  "link",
  "publish",
  "camera",
  "exportToPdf",
  "linkedEdgeless",
  "quote",
  "checkBoxCheckLinear",
  "exportToPng",
  "linkedPage",
  "save",
  "cloudWorkspace",
  "exportToSvg",
  "localData",
  "shape",
  "code",
  "favorite",
  "localWorkspace",
  "style",
  "codeBlock",
  "file",
  "lock",
  "tag",
  "collaboration",
  "folder",
  "multiSelect",
  "tags",
  "colorPicker",
  "frame",
  "new",
  "today",
  "contactWithUs",
  "grid",
  "now",
  "upgrade",
  "darkMode",
  "grouping",
  "number",
  "userGuide",
  "databaseKanbanView",
  "image",
  "numberedList",
  "view",
  "databaseListView",
  "inbox",
  "other",
  "viewLayers",
  "databaseTableView",
  "info",
  "page",
  "attachment",
  "delete",
  "issue",
  "paste",
  "heartbreak",
  "edgeless",
  "journal",
  "payment",
  "member",
] as const;

export type WorkspacePropertyIconName =
  (typeof WorkspacePropertyIconNames)[number];

// Explicit finite allowlist (cd486beee): keeps the icon bundle tree-shakeable
// and prevents namespace-importing the entire icon catalogue at runtime.
const PROPERTY_ICON_ALLOWLIST = {
  account: AccountIcon,
  ai: AiIcon,
  appearance: AppearanceIcon,
  attachment: AttachmentIcon,
  bookmark: BookmarkIcon,
  bulletedList: BulletedListIcon,
  camera: CameraIcon,
  checkBoxCheckLinear: CheckBoxCheckLinearIcon,
  cloudWorkspace: CloudWorkspaceIcon,
  code: CodeIcon,
  codeBlock: CodeBlockIcon,
  collaboration: CollaborationIcon,
  colorPicker: ColorPickerIcon,
  contactWithUs: ContactWithUsIcon,
  darkMode: DarkModeIcon,
  databaseKanbanView: DatabaseKanbanViewIcon,
  databaseListView: DatabaseListViewIcon,
  databaseTableView: DatabaseTableViewIcon,
  dateTime: DateTimeIcon,
  delete: DeleteIcon,
  edgeless: EdgelessIcon,
  email: EmailIcon,
  embedWeb: EmbedWebIcon,
  eraser: EraserIcon,
  exportToHtml: ExportToHtmlIcon,
  exportToMarkdown: ExportToMarkdownIcon,
  exportToPdf: ExportToPdfIcon,
  exportToPng: ExportToPngIcon,
  exportToSvg: ExportToSvgIcon,
  favorite: FavoriteIcon,
  file: FileIcon,
  folder: FolderIcon,
  frame: FrameIcon,
  grid: GridIcon,
  grouping: GroupingIcon,
  heartbreak: HeartbreakIcon,
  image: ImageIcon,
  inbox: InboxIcon,
  info: InfoIcon,
  issue: IssueIcon,
  journal: JournalIcon,
  keyboard: KeyboardIcon,
  layer: LayerIcon,
  layout: LayoutIcon,
  lightMode: LightModeIcon,
  link: LinkIcon,
  linkedEdgeless: LinkedEdgelessIcon,
  linkedPage: LinkedPageIcon,
  localData: LocalDataIcon,
  localWorkspace: LocalWorkspaceIcon,
  lock: LockIcon,
  member: MemberIcon,
  multiSelect: MultiSelectIcon,
  new: NewIcon,
  now: NowIcon,
  number: NumberIcon,
  numberedList: NumberedListIcon,
  other: OtherIcon,
  page: PageIcon,
  paste: PasteIcon,
  payment: PaymentIcon,
  pen: PenIcon,
  pin: PinIcon,
  presentation: PresentationIcon,
  progress: ProgressIcon,
  publish: PublishIcon,
  quote: QuoteIcon,
  save: SaveIcon,
  shape: ShapeIcon,
  style: StyleIcon,
  tag: TagIcon,
  tags: TagsIcon,
  text: TextIcon,
  today: TodayIcon,
  upgrade: UpgradeIcon,
  userGuide: UserGuideIcon,
  view: ViewIcon,
  viewLayers: ViewLayersIcon,
} satisfies Record<WorkspacePropertyIconName, SvgIconComponent>;

export function iconNameToComponent(
  name: WorkspacePropertyIconName,
): SvgIconComponent {
  const component = Object.hasOwn(PROPERTY_ICON_ALLOWLIST, name)
    ? PROPERTY_ICON_ALLOWLIST[name]
    : undefined;
  if (!component) {
    throw new Error(`Unsupported workspace property icon: ${name}`);
  }
  return component;
}

function resolvePropertyGlyph(
  property: DocCustomPropertyInfo,
): SvgIconComponent {
  if (property.icon && Object.hasOwn(PROPERTY_ICON_ALLOWLIST, property.icon)) {
    return iconNameToComponent(property.icon as WorkspacePropertyIconName);
  }
  if (isSupportedWorkspacePropertyType(property.type)) {
    return WorkspacePropertyTypes[property.type].icon;
  }
  return WorkspacePropertyTypes.text.icon;
}

export interface WorkspacePropertyIconProps extends SVGProps<SVGSVGElement> {
  propertyInfo: DocCustomPropertyInfo;
}

export function WorkspacePropertyIcon({
  propertyInfo,
  ...rest
}: WorkspacePropertyIconProps) {
  const Glyph = resolvePropertyGlyph(propertyInfo);
  return <Glyph {...rest} />;
}

export interface WorkspacePropertyIconSelectorProps {
  propertyInfo: DocCustomPropertyInfo;
  readonly?: boolean;
  onSelectedChange: (icon: WorkspacePropertyIconName) => void;
}

function PropertyIconGrid({
  currentIcon,
  onPick,
}: {
  currentIcon?: string | null;
  onPick: (icon: WorkspacePropertyIconName) => void;
}) {
  return (
    <MenuScrollableSection maxHeight="default">
      <SimpleGrid cols={6} p="xs" spacing="xs">
        {WorkspacePropertyIconNames.map((iconId) => {
          const Glyph = iconNameToComponent(iconId);
          const isCurrent = iconId === currentIcon;
          return (
            <IconButton
              key={iconId}
              aria-label={iconId}
              aria-pressed={isCurrent}
              data-name={iconId}
              icon={<Glyph />}
              onClick={() => onPick(iconId)}
              variant={isCurrent ? "primary" : "plain"}
            />
          );
        })}
      </SimpleGrid>
    </MenuScrollableSection>
  );
}

/** Icon picker popover for custom workspace property metadata. */
export function WorkspacePropertyIconSelector({
  onSelectedChange,
  propertyInfo,
  readonly,
}: WorkspacePropertyIconSelectorProps) {
  const i18n = useI18n();
  const triggerButton = (
    <IconButton
      aria-label={propertyInfo.name || propertyInfo.type}
      data-myoxus-ui-role="button:icon-only:property-icon-selector"
      disabled={readonly}
      icon={<WorkspacePropertyIcon propertyInfo={propertyInfo} />}
    />
  );

  if (readonly) {
    return triggerButton;
  }

  return (
    <Menu
      contentOptions={{ panelWidth: "display" }}
      items={
        <>
          <MenuSectionLabel>
            {i18n["com.myoxus.page-properties.icons"]()}
          </MenuSectionLabel>
          <PropertyIconGrid
            currentIcon={propertyInfo.icon}
            onPick={onSelectedChange}
          />
        </>
      }
    >
      {triggerButton}
    </Menu>
  );
}
