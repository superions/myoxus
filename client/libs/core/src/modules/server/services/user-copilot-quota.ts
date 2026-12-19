import { OnEvent, Service } from "@myoxus/infra";

import { UserCopilotQuota } from "../entities/user-copilot-quota";
import { AccountChanged } from "../events/account-changed";

@OnEvent(AccountChanged, (e) => e.onAccountChanged)
export class UserCopilotQuotaService extends Service {
  copilotQuota = this.framework.createEntity(UserCopilotQuota);

  onAccountChanged() {
    this.copilotQuota.reset();
  }
}
