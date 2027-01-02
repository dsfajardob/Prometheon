import type { ReactElement } from 'react';
import { Meter, Segments } from '@prometheon/ui';
import type { SpecimenEntry } from '../specimenContext';

function MetersSpecimen(): ReactElement {
  return (
    <div className="flex flex-col gap-4">
      <div className="grid grid-cols-1 gap-3 sm:grid-cols-2">
        <Meter variant="bar" value={73} label="Weekly quota" valueText="73% remaining" note="Resets in 2d 4h" first />
        <Meter variant="bar" value={14} label="5-hour window" valueText="14% remaining" note="Low headroom" last />
      </div>
      <div className="grid grid-cols-1 gap-4 sm:grid-cols-2">
        <Meter variant="ring" value={64} label="Ring dial" valueText="64% remaining" note="Resets in 3h 12m" />
        <Meter variant="gauge" value={49} label="Needle gauge" valueText="49% remaining" lowZone={0.2} criticalZone={0.05} goodZone={0.65} note="Low < 20% · Good >= 65%" />
      </div>
      <div className="grid grid-cols-1 gap-3 sm:grid-cols-2">
        <Meter variant="numeral" value={12} label="Display numeral" valueText="12% remaining" note="Lowest remaining window" />
        <div className="flex flex-col justify-center gap-2.5">
          <div className="flex flex-col gap-1">
            <span className="text-2xs text-muted-foreground">Turns (segments)</span>
            <Segments variant="segments" total={6} completed={3} currentIndex={3} ariaLabel="Turn 4 of 6" className="h-2 w-full" />
          </div>
          <div className="flex flex-col gap-1">
            <span className="text-2xs text-muted-foreground">Turns (bar)</span>
            <Segments variant="bar" total={6} completed={4} ariaLabel="4 of 6 turns complete" className="h-1.5 w-full" />
          </div>
        </div>
      </div>
    </div>
  );
}

export const specimenEntry: SpecimenEntry = {
  id: 'meters',
  title: 'Meters & segments',
  order: 35,
  parts: [
    'meter', 'meter-fill', 'meter-numeral', 'meter-unit', 'meter-zone',
    'meter-needle', 'meter-scale', 'meter-note', 'segments', 'segment',
  ],
  render: (): ReactElement => <MetersSpecimen />,
};
