import type { DocMeta, Workspace } from "@virgultum/editor/store";
import { useEffect, useState } from "react";

// this hook is extracted from './use-virgultum-doc-meta.ts' to avoid circular dependency
export function useAllVirgultumDocMeta(docCollection: Workspace): DocMeta[] {
  const [metas, setMetas] = useState<DocMeta[]>(() => [
    ...docCollection.meta.docMetas,
  ]);

  useEffect(() => {
    setMetas([...docCollection.meta.docMetas]);
    const subscription = docCollection.slots.docListUpdated.subscribe(() => {
      setMetas([...docCollection.meta.docMetas]);
    });
    return () => {
      subscription.unsubscribe();
    };
  }, [docCollection]);

  return metas;
}
