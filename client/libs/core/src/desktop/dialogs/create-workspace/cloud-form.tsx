// SPDX-License-Identifier: AGPL-3.0-or-later
import {
  AssistantFolderDestinationKind,
  AssistantInputTarget,
  AssistantValueType,
  type AssistantPackageFragmentFragment,
  type AssistanceMode,
} from "@myoxus/graphql";
import { useI18n } from "@myoxus/i18n";
import {
  FormSelect,
  Input,
  MyoxusText,
  Stack,
  Switch,
} from "@myoxus/ui-facade";
import { type ReactNode, useMemo, useState } from "react";
import {
  assistantText,
  assistantValue,
  assistantVisible,
  visibleAssistantAnswers,
  type AssistantAnswers,
} from "@myoxus/core/modules/database/presentation/values";
import { useAssistantFormValidation } from "@myoxus/core/modules/database/presentation/use-form-validation";
import { workspaceInitialAnswers } from "./model";

export type SelectedWorkspaceSetupSubmission = {
  descriptor: AssistantPackageFragmentFragment;
  answers: AssistantAnswers;
};

/** Bind Empty and the confirmed personal mode internally, while optionally
 * exposing server-catalog starter packages (Explore Myoxus, Personal Knowledge,
 * Team Wiki) behind a single Mantine/Facade selector that defaults to Empty. */
export function WorkspaceCloudForm({
  descriptor,
  setupDescriptors = [],
  selectedSetupId = null,
  onSelectSetup,
  setupAnswers = {},
  onSetupAnswersChange,
  mode,
  name,
  onNameChange,
  disabled,
  target,
  children,
  onSubmit,
  nameError,
}: {
  descriptor: AssistantPackageFragmentFragment;
  setupDescriptors?: readonly AssistantPackageFragmentFragment[];
  selectedSetupId?: string | null;
  onSelectSetup?: (packageId: string | null) => void;
  setupAnswers?: AssistantAnswers;
  onSetupAnswersChange?: (answers: AssistantAnswers) => void;
  mode: AssistanceMode;
  name: string;
  onNameChange: (value: string) => void;
  disabled: boolean;
  target: ReactNode;
  nameError?: string;
  children: (
    answers: AssistantAnswers,
    validate: () => boolean,
    form: ReactNode,
  ) => ReactNode;
  onSubmit: (
    answers: AssistantAnswers,
    setup?: SelectedWorkspaceSetupSubmission,
  ) => void;
}) {
  const t = useI18n();
  const [setupValidationChecked, setSetupValidationChecked] = useState(false);
  const answers = workspaceInitialAnswers(descriptor, name, mode);
  const validation = useAssistantFormValidation(descriptor, answers);
  const input = descriptor.inputs.find(
    (item) => item.target === AssistantInputTarget.WorkspaceName,
  );
  const selectedSetup = useMemo(
    () =>
      selectedSetupId
        ? (setupDescriptors.find(
            (item) => item.identity.id === selectedSetupId,
          ) ?? null)
        : null,
    [selectedSetupId, setupDescriptors],
  );
  const starterOptions = useMemo(
    () => [
      {
        value: descriptor.identity.id,
        label: assistantText(descriptor.name, t.language),
      },
      ...setupDescriptors.map((item) => ({
        value: item.identity.id,
        label: assistantText(item.name, t.language),
      })),
    ],
    [descriptor, setupDescriptors, t.language],
  );

  const visibleSetupInputs = useMemo(() => {
    if (!selectedSetup) return [];
    return selectedSetup.inputs.filter((item) =>
      assistantVisible(item.visibleWhen, setupAnswers),
    );
  }, [selectedSetup, setupAnswers]);

  const invalidSetupFolderIds = useMemo(() => {
    const invalid = new Set<string>();
    if (!selectedSetup) return invalid;
    for (const item of visibleSetupInputs) {
      if (
        item.required &&
        item.valueType === AssistantValueType.Folder &&
        !setupAnswers[item.id]?.folder?.name?.trim()
      ) {
        invalid.add(item.id);
      }
    }
    return invalid;
  }, [selectedSetup, setupAnswers, visibleSetupInputs]);

  const validateAll = () => {
    const baseValid = validation.validate();
    if (!selectedSetup) return baseValid;
    setSetupValidationChecked(true);
    return baseValid && invalidSetupFolderIds.size === 0;
  };

  const form = (
    <form
      ref={validation.formRef}
      id="create-workspace-form"
      onSubmit={(event) => {
        event.preventDefault();
        if (!validateAll()) return;
        const normalizedSetup = selectedSetup
          ? {
              descriptor: selectedSetup,
              answers: visibleAssistantAnswers(
                selectedSetup,
                setupAnswers,
                false,
              ),
            }
          : undefined;
        onSubmit(answers, normalizedSetup);
      }}
    >
      <Stack gap="sm">
        <Input
          autoFocus
          data-autofocus
          data-testid="create-workspace-input"
          data-assistant-input={input?.id}
          label={
            input
              ? assistantText(input.label, t.language)
              : t["com.myoxus.nameWorkspace.subtitle.workspace-name"]()
          }
          required
          disabled={disabled}
          maxLength={64}
          value={name}
          error={
            nameError ||
            (input && validation.invalidInputs.has(input.id)
              ? t["com.myoxus.document-metadata.validation.required"]({
                  label: assistantText(input.label, t.language),
                })
              : undefined)
          }
          onChange={onNameChange}
        />
        {setupDescriptors.length > 0 && onSelectSetup ? (
          <Stack gap="xs">
            <FormSelect
              data={starterOptions}
              data-testid="create-workspace-starter-select"
              label={t["com.myoxus.create-workspace.starter-label"]()}
              value={selectedSetup?.identity.id ?? descriptor.identity.id}
              disabled={disabled}
              onChange={(next) => {
                setSetupValidationChecked(false);
                onSelectSetup(next === descriptor.identity.id ? null : next);
              }}
            />
            <MyoxusText tone="secondary" typographySlot="body-small">
              {assistantText(
                (selectedSetup ?? descriptor).description,
                t.language,
              )}
            </MyoxusText>
          </Stack>
        ) : null}
        {selectedSetup && onSetupAnswersChange ? (
          <Stack gap="xs" data-testid="create-workspace-setup-options">
            {visibleSetupInputs.map((item) => {
              const label = assistantText(item.label, t.language);
              if (item.valueType === AssistantValueType.Folder) {
                const folderName = setupAnswers[item.id]?.folder?.name ?? "";
                return (
                  <Input
                    key={item.id}
                    data-testid={`create-workspace-setup-input-${item.id}`}
                    label={label}
                    required={item.required}
                    disabled={disabled}
                    maxLength={64}
                    value={folderName}
                    error={
                      setupValidationChecked &&
                      invalidSetupFolderIds.has(item.id)
                        ? t["com.myoxus.document-metadata.validation.required"](
                            { label },
                          )
                        : undefined
                    }
                    onChange={(value) => {
                      onSetupAnswersChange({
                        ...setupAnswers,
                        [item.id]: assistantValue(AssistantValueType.Folder, {
                          folder: {
                            kind: AssistantFolderDestinationKind.New,
                            id: null,
                            name: value,
                            parent: null,
                          },
                        }),
                      });
                    }}
                  />
                );
              }
              if (item.valueType === AssistantValueType.Boolean) {
                const checked = Boolean(setupAnswers[item.id]?.boolean);
                return (
                  <Switch
                    key={item.id}
                    data-testid={`create-workspace-setup-input-${item.id}`}
                    checked={checked}
                    disabled={disabled}
                    onChange={(nextChecked) => {
                      onSetupAnswersChange({
                        ...setupAnswers,
                        [item.id]: assistantValue(AssistantValueType.Boolean, {
                          boolean: nextChecked,
                        }),
                      });
                    }}
                  >
                    {label}
                  </Switch>
                );
              }
              return null;
            })}
          </Stack>
        ) : null}
        {target}
      </Stack>
    </form>
  );
  return children(answers, validateAll, form);
}
