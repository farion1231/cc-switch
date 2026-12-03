import React from "react";
import { useTranslation } from "react-i18next";
import { useStepcodeAccountQuota } from "@/hooks/useStepcodeAccountQuota";
import { SubscriptionQuotaView } from "@/components/SubscriptionQuotaFooter";
import { useQuotaDisplay } from "@/components/quota/useQuotaDisplay";

interface StepcodeAccountQuotaFooterProps {
  accountId: string;
  inline?: boolean;
  isCurrent?: boolean;
}

/**
 * Step Code Official Step Plan card quota footer.
 * Shares the `["stepcodeAccountQuota", accountId]` React Query cache with Auth Center.
 */
const StepcodeAccountQuotaFooter: React.FC<StepcodeAccountQuotaFooterProps> = ({
  accountId,
  inline = false,
  isCurrent = false,
}) => {
  const { t } = useTranslation();
  const display = useQuotaDisplay();
  const {
    data: quota,
    isFetching: loading,
    refetch,
    manualIdle,
  } = useStepcodeAccountQuota(accountId, {
    enabled: true,
    autoQuery: isCurrent,
  });

  return (
    <SubscriptionQuotaView
      quota={quota}
      loading={loading}
      refetch={refetch}
      idle={manualIdle}
      inline={inline}
      display={display}
      emptyText={t("stepcode.official.noSubscription")}
    />
  );
};

export default StepcodeAccountQuotaFooter;
