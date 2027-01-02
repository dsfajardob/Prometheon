import { createContext } from 'react';
import type { Context } from 'react';
import type { DashboardApiClient } from '@prometheon/domain';

/** The consumption Dashboard's client, given by the workbench; `null` without a daemon. */
export const DashboardClientContext: Context<DashboardApiClient | null> = createContext<DashboardApiClient | null>(null);
