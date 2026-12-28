import { getArtworkUrl } from "@myoxus/theme/artwork";
import { ThemedImg } from "@myoxus/ui-facade";

export const EmptyHistoryShape = () => (
  <ThemedImg
    lightSrc={getArtworkUrl("history")}
    alt=""
    style={{ width: "12.5rem", height: "auto" }}
  />
);
