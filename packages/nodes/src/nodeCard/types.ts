import type { ReactNode } from 'react';
import type {
  FlowNode,
  NodeId,
  NodeRuntimeState,
  PortSpec,
  ThemePartKind,
  ThemePartVariant,
  ThemeSlotValues,
  ThemeStatusName,
} from '@prometheon/contracts';
import type { BadgeTone } from '@prometheon/ui';

export type ZoomDetailTier = 'far' | 'middle' | 'near';

export type NodePortsPlace = ThemeSlotValues['node.ports'];

/**
 * A node card that turns over (`FlipCard`): its back is drawn only while it is turned. The ports
 * stay outside both faces, so wiring and the node's measured size are untouched by a turn.
 */
export interface NodeCardTurn {
  readonly turned: boolean;
  readonly onTurnedChange: (turned: boolean) => void;
  /** What the card is, in the turn button's name ("Turn Market Analyst over"). */
  readonly label: string;
  readonly renderBack: () => ReactNode;
  /** The least height of both faces in px: the front's own least height, so its box never changes. */
  readonly minHeight: number;
}

export interface NodeCardShellProps {
  readonly nodeId: NodeId;
  readonly title: string;
  readonly kindLabel: string;
  readonly kindBadgeTone: BadgeTone;
  readonly accentClass: string;
  readonly icon: ReactNode;
  readonly selected: boolean;
  readonly runtime: NodeRuntimeState | undefined;
  readonly inputs: readonly PortSpec[];
  readonly outputs: readonly PortSpec[];
  readonly maxIterations?: number;
  readonly children: ReactNode;
  readonly testId?: string;
  readonly widthClass?: string | undefined;
  readonly minHeightClass?: string | undefined;
  readonly agentId?: string | null | undefined;
  readonly headerRight?: ReactNode | undefined;
  readonly footerSlot?: ReactNode | undefined;
  readonly node?: FlowNode | undefined;
  readonly disabled?: boolean | undefined;
  readonly zoomTier?: ZoomDetailTier | undefined;
  readonly middleSlot?: ReactNode | undefined;
  readonly cardVariant?: ThemePartVariant<'node-card'> | undefined;
  readonly nodeKind?: ThemePartKind<'node-card'> | undefined;
  readonly portShape?: ThemePartVariant<'port'> | undefined;
  readonly portsPlace?: NodePortsPlace | undefined;
  readonly dragging?: boolean | undefined;
  readonly turn?: NodeCardTurn | undefined;
}

export interface NodeCardFrameProps {
  readonly nodeId: NodeId;
  readonly title: string;
  readonly kindLabel: string;
  readonly kindBadgeTone: BadgeTone;
  readonly accentClass: string;
  readonly icon: ReactNode;
  readonly selected: boolean;
  readonly isDisabled: boolean;
  readonly dragging: boolean;
  readonly partKind: ThemePartKind<'node-card'> | undefined;
  readonly partStatus: ThemeStatusName;
  readonly portShape: ThemePartVariant<'port'>;
  readonly portsPlace?: NodePortsPlace | undefined;
  readonly runtime: NodeRuntimeState | undefined;
  readonly inputs: readonly PortSpec[];
  readonly outputs: readonly PortSpec[];
  readonly maxIterations: number | undefined;
  readonly children: ReactNode;
  readonly testId: string | undefined;
  readonly widthClass: string | undefined;
  readonly minHeightClass: string | undefined;
  readonly trimmedAgentId: string;
  readonly headerRight: ReactNode | undefined;
  readonly footerSlot: ReactNode | undefined;
  readonly zoomTier: ZoomDetailTier;
  readonly middleSlot: ReactNode | undefined;
  readonly turn: NodeCardTurn | undefined;
}
