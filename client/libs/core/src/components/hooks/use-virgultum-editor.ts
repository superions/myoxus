import { LiveData, useLiveData } from "@myoxus/infra";
import { type SetStateAction, useCallback } from "react";

import type { MyoxusEditorContainer } from "../../editor/virgultum/doc-editor";

const activeEditorContainer$ = new LiveData<MyoxusEditorContainer | null>(null);

export function useActiveVirgultumEditor(): [
  MyoxusEditorContainer | null,
  React.Dispatch<SetStateAction<MyoxusEditorContainer | null>>,
] {
  const editorContainer = useLiveData(activeEditorContainer$);
  const setEditorContainer = useCallback<
    React.Dispatch<SetStateAction<MyoxusEditorContainer | null>>
  >((next) => {
    const resolved =
      typeof next === "function" ? next(activeEditorContainer$.value) : next;
    activeEditorContainer$.next(resolved);
  }, []);

  return [editorContainer, setEditorContainer];
}
