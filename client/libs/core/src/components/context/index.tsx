import { ThemeProvider } from "@myoxus/core/components/theme-provider";
import { ProviderComposer } from "@myoxus/ui-facade";
import { MyoxusUIProvider } from "@myoxus/ui-facade/provider";
import { type PropsWithChildren, useMemo } from "react";

import { useImageAntialiasing } from "../hooks/use-image-antialiasing";

export type MyoxusContextProps = PropsWithChildren;

export function MyoxusContext(props: MyoxusContextProps) {
  useImageAntialiasing();
  return (
    <ProviderComposer
      contexts={useMemo(
        () => [
          <ThemeProvider key="ThemeProvider" />,
          <MyoxusUIProvider key="MyoxusUIProvider" />,
        ],
        [],
      )}
    >
      {props.children}
    </ProviderComposer>
  );
}
