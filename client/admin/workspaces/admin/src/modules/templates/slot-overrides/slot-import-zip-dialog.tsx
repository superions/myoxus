/**
 * Modal dialog for transactional sparse ZIP imports of Mail or Standard HTML
 * template slot overrides.
 */
import type { TemplateSlotScope } from "@myoxus/graphql";
import { useI18n } from "@myoxus/i18n";
import { UploadIcon } from "@myoxus/icons/react";
import {
  Button,
  DialogFooterActions,
  Divider,
  Modal,
  MonoText,
  notify,
  SettingsNotice,
  Stack,
  UploadTarget,
} from "@myoxus/ui-facade";
import { useCallback, useState } from "react";

import { formatAdminBytes } from "../../../utils/locale-format";
import {
  type TemplateSlotZipImportResult,
  useImportTemplateSlotOverridesZipMutation,
} from "./api";

export function SlotImportZipDialog({
  scope,
  open,
  onClose,
  onImported,
}: {
  scope: TemplateSlotScope;
  open: boolean;
  onClose: () => void;
  onImported: (result: TemplateSlotZipImportResult) => void;
}) {
  const i18n = useI18n();
  const importMutation = useImportTemplateSlotOverridesZipMutation();
  const [file, setFile] = useState<File | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [importing, setImporting] = useState(false);

  const handleClose = useCallback(() => {
    if (importing) return;
    setFile(null);
    setError(null);
    onClose();
  }, [importing, onClose]);

  const handleFiles = useCallback((files: File[]) => {
    setError(null);
    setFile(files[0] ?? null);
  }, []);

  const handleImport = useCallback(async () => {
    if (!file || importing) return;
    setImporting(true);
    setError(null);
    try {
      const response = await importMutation.trigger({ scope, file });
      const result = response.admin.importTemplateSlotOverridesZip;
      notify.success({
        title: i18n.t("admin.templates.slots.toast.imported", {
          imported: result.importedCount,
          skipped: result.skippedUnchangedCount,
          deleted: result.deletedCount,
        }),
      });
      setFile(null);
      onImported(result);
      onClose();
    } catch (err) {
      const message = err instanceof Error ? err.message : String(err);
      setError(message);
      notify.error({
        title: i18n.t("admin.templates.slots.toast.import-failed"),
        message,
      });
    } finally {
      setImporting(false);
    }
  }, [file, i18n, importMutation, importing, onClose, onImported, scope]);

  return (
    <Modal
      open={open}
      onOpenChange={(nextOpen) => {
        if (!nextOpen) handleClose();
      }}
      title={i18n.t("admin.templates.slots.import.title")}
      description={i18n.t("admin.templates.slots.import.description")}
      data-testid="slot-import-zip-dialog"
    >
      <Stack>
        <UploadTarget
          title={i18n.t("admin.templates.slots.import.choose-zip")}
          description={i18n.t("admin.templates.slots.import.hint")}
          pickLabel={i18n.t("admin.templates.slots.import.choose-zip")}
          accept=".zip,application/zip"
          disabled={importing}
          data-testid="slot-import-zip-target"
          onFiles={handleFiles}
        />

        {file ? (
          <SettingsNotice tone="neutral" title={file.name}>
            <MonoText>
              {formatAdminBytes(i18n.language, file.size, { fallback: "0 B" })}
            </MonoText>
          </SettingsNotice>
        ) : null}

        {error ? (
          <SettingsNotice
            tone="error"
            title={i18n.t("admin.templates.slots.toast.import-failed")}
            data-testid="slot-import-zip-error"
          >
            {error}
          </SettingsNotice>
        ) : null}

        <Divider />
        <DialogFooterActions>
          <Button
            variant="secondary"
            onClick={handleClose}
            disabled={importing}
          >
            {i18n.t("admin.actions.cancel")}
          </Button>
          <Button
            variant="primary"
            prefix={<UploadIcon aria-hidden />}
            loading={importing}
            disabled={!file || importing}
            onClick={() => void handleImport()}
            data-testid="slot-import-zip-submit"
          >
            {i18n.t("admin.templates.slots.action.import-zip")}
          </Button>
        </DialogFooterActions>
      </Stack>
    </Modal>
  );
}
