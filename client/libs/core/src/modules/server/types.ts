import type {
  CredentialsRequirementType,
  OAuthProviderType,
  ServerDeploymentType,
  ServerFeature,
} from "@myoxus/graphql";

export interface ServerMetadata {
  id: string;

  baseUrl: string;
}

export interface ServerClientCompatibility {
  minDesktopVersion: string;
  minWebSocketProtocolVersion: string;
}

export interface ServerConfig {
  serverName: string;
  features: ServerFeature[];
  oauthProviders: OAuthProviderType[];
  samlEnabled?: boolean;
  samlDisplayName?: string | null;
  type: ServerDeploymentType;
  initialized?: boolean;
  version?: string;
  credentialsRequirement: CredentialsRequirementType;
  /** Operator-configured Desktop download URL (empty falls back to BUILD_CONFIG.downloadUrl). */
  downloadUrl?: string;
  /** When true, the editor uses execCommand clipboard fallback (no HTTPS required). */
  clipboardHttpFallback?: boolean;
  /** Admin-configured list of allowed locale codes for the web frontend language selector. */
  availableLocales?: string[];
  preview?: {
    maxConcurrentRequests: number;
    requestTimeoutMs: number;
    retryCount: number;
  };
  /** Non-blocking Server ↔ Desktop version compatibility floors (Electron-only read). */
  clientCompatibility?: ServerClientCompatibility;
}
