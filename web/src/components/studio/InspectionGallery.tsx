import { useEffect, useRef } from 'react';
import type { VisualCompilerReport } from '../../lib/drawplate';
import { VIEW, type Project } from '../ProjectMode';
import { reveal } from './reveal';

const BUDDIES: Record<string, string> = {
  mug: 'next to a mug',
  iphone: 'next to a phone',
  hand: 'next to a hand',
  cat: 'next to a cat',
};
const buddy = (xray: VisualCompilerReport | null) =>
  BUDDIES[xray?.suggestedScaleBuddy ?? ''] ?? BUDDIES.mug;

/**
 * Six views cut out of the engine's 1200 by 800 sheet, without its small built-in labels. They
 * take the plate's place only when there is no 3D model to show.
 */
export function InspectionViews({ project }: { project: Project }) {
  const { png, dropPng, data, spot } = project;
  const target = useRef<HTMLElement>(null);
  useEffect(() => {
    if (spot && png) reveal(target.current, 'center');
  }, [spot, png]);
  if (!data) return null;
  if (!png)
    return (
      <p className="views-none">
        The pictures could not be made for this model. Look at it in Snapmaker Orca before you print.
      </p>
    );
  const captions: Record<number, string> = {
    [VIEW.front]: 'Front view',
    [VIEW.above]: 'From above',
    [VIEW.size]: 'Size check, ' + buddy(data.report.xrayReport),
    [VIEW.back]: 'Back view',
    [VIEW.inside]: 'Inside cut',
    [VIEW.tricky]: 'Overhang check',
  };
  return (
    <div className="views">
      {[VIEW.front, VIEW.above, VIEW.size, VIEW.back, VIEW.inside, VIEW.tricky].map((index) => {
        const wanted = spot?.view === index;
        return (
          <figure key={index} ref={wanted ? target : undefined} data-wanted={wanted || undefined}>
            <svg viewBox="8 36 384 336" width="100%" role="img" aria-label={captions[index]}>
              <image
                href={png}
                x={-400 * (index % 3)}
                y={-400 * Math.floor(index / 3)}
                width="1200"
                height="800"
                onError={dropPng}
              />
            </svg>
            <figcaption>{captions[index]}</figcaption>
          </figure>
        );
      })}
    </div>
  );
}
