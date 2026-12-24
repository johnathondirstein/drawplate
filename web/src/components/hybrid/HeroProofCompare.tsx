import { useEffect, useRef, useState, type KeyboardEvent } from 'react';
import {
  COMPARISON_TABS,
  type ComparisonTab,
  type ComparisonTabId,
} from '../../data/empiricalProof';
import { evidenceWords } from '../../data/evidence';
import { EmpiricalChart } from './EmpiricalChart';
import './hybrid.css';

function tabFromHash(): ComparisonTabId {
  const raw = (typeof window !== 'undefined' ? window.location.hash.slice(1) : '') as ComparisonTabId;
  return COMPARISON_TABS.some((t) => t.id === raw) ? raw : 'clean-undersides';
}

const calmMotion = () =>
  typeof window !== 'undefined' && !!window.matchMedia?.('(prefers-reduced-motion: reduce)').matches;

/** `asked` is set when a row further down the page wants its photo shown. */
export function HeroProofCompare({ asked }: { asked?: { id: ComparisonTabId } }) {
  const box = useRef<HTMLDivElement>(null);
  const [activeId, setActiveId] = useState<ComparisonTabId>(tabFromHash);
  const [showMesh, setShowMesh] = useState(false);
  const [showVideo, setShowVideo] = useState(false);
  const [lightboxOpen, setLightboxOpen] = useState(false);
  const dialogRef = useRef<HTMLDialogElement>(null);
  const tabRefs = useRef<(HTMLButtonElement | null)[]>([]);

  const tab: ComparisonTab =
    COMPARISON_TABS.find((t) => t.id === activeId) ?? COMPARISON_TABS[0];

  useEffect(() => {
    function onHash() {
      setActiveId(tabFromHash());
      setShowMesh(false);
      setShowVideo(false);
    }
    window.addEventListener('hashchange', onHash);
    return () => window.removeEventListener('hashchange', onHash);
  }, []);

  // A shared address such as /#stray-swap-catch lands on the photo, not at the top of the page.
  useEffect(() => {
    if (COMPARISON_TABS.some((t) => t.id === window.location.hash.slice(1)))
      box.current?.scrollIntoView({ block: 'start' });
  }, []);

  useEffect(() => {
    if (!asked) return;
    selectTab(asked.id);
    box.current?.scrollIntoView({ block: 'start', behavior: calmMotion() ? 'auto' : 'smooth' });
    // The keyboard goes along, without a second jump of the page.
    tabRefs.current[COMPARISON_TABS.findIndex((t) => t.id === asked.id)]?.focus({ preventScroll: true });
  }, [asked]);

  useEffect(() => {
    const dlg = dialogRef.current;
    if (!dlg) return;
    if (lightboxOpen && !dlg.open) dlg.showModal();
    if (!lightboxOpen && dlg.open) dlg.close();
  }, [lightboxOpen]);

  function selectTab(id: ComparisonTabId, focusIndex?: number) {
    setActiveId(id);
    setShowMesh(false);
    setShowVideo(false);
    if (focusIndex !== undefined) tabRefs.current[focusIndex]?.focus();
    try {
      history.replaceState(history.state, '', '#' + id);
    } catch {}
  }

  function onTabKeyDown(e: KeyboardEvent<HTMLButtonElement>, idx: number) {
    const count = COMPARISON_TABS.length;
    let next: number | null = null;
    if (e.key === 'ArrowRight') next = (idx + 1) % count;
    else if (e.key === 'ArrowLeft') next = (idx - 1 + count) % count;
    else if (e.key === 'Home') next = 0;
    else if (e.key === 'End') next = count - 1;
    if (next !== null) {
      e.preventDefault();
      selectTab(COMPARISON_TABS[next].id, next);
    }
  }

  const base = import.meta.env.BASE_URL;
  const mediaSrc =
    showMesh && tab.alternateMesh ? base + tab.alternateMesh.file : base + tab.file;
  const mediaAlt = showMesh && tab.alternateMesh ? tab.alternateMesh.alt : tab.alt;
  const reducedMotion = calmMotion();
  // The timelapse rests on a different record than the photo and the chart beside it.
  const video = showVideo ? tab.timelapse : undefined;
  const tabDomId = `proof-tab-${tab.id}`;
  const panelDomId = `proof-panel-${tab.id}`;

  return (
    <div className="hcompare" ref={box}>
      <div className="hcompare-tabs" role="tablist" aria-label="Snapmaker U1 examples">
        {COMPARISON_TABS.map((item, idx) => {
          const selected = item.id === tab.id;
          return (
            <button
              key={item.id}
              ref={(el) => {
                tabRefs.current[idx] = el;
              }}
              id={`proof-tab-${item.id}`}
              type="button"
              role="tab"
              className="hcompare-tab"
              aria-selected={selected}
              aria-controls={selected ? panelDomId : undefined}
              tabIndex={selected ? 0 : -1}
              onClick={() => selectTab(item.id)}
              onKeyDown={(e) => onTabKeyDown(e, idx)}
            >
              {item.label}
            </button>
          );
        })}
      </div>

      <div id={panelDomId} role="tabpanel" aria-labelledby={tabDomId}>
        {tab.showAbTags && !showVideo && (
          <div className="hcompare-ab-mobile" aria-hidden="true">
            <span className="hcompare-ab-tag">Without Drawplate</span>
            <span className="hcompare-ab-tag hcompare-ab-tag-with">With Drawplate</span>
          </div>
        )}

        <figure className="hcompare-photo">
          {tab.showAbTags && !showVideo && (
            <div className="hcompare-ab-tags">
              <span className="hcompare-ab-tag">Without Drawplate</span>
              <span className="hcompare-ab-tag hcompare-ab-tag-with">With Drawplate</span>
            </div>
          )}

          {tab.photoBadge && !showMesh && !showVideo && (
            <span className="hcompare-photo-badge">{tab.photoBadge}</span>
          )}

          {showVideo && tab.timelapse ? (
            <video
              className="hcompare-video"
              src={base + tab.timelapse.videoFile}
              poster={base + tab.timelapse.posterFile}
              aria-label={tab.timelapse.alt}
              controls
              muted
              loop
              playsInline
              autoPlay={!reducedMotion}
            />
          ) : (
            <img
              src={mediaSrc}
              alt={mediaAlt}
              loading="eager"
              decoding="async"
              className={showMesh ? 'hcompare-img hcompare-img-mesh' : `hcompare-img ${tab.cropClass}`}
            />
          )}

          {tab.timelapse && (
            <button
              type="button"
              className="hcompare-tool hcompare-tool-alt"
              onClick={() => setShowVideo((v) => !v)}
            >
              {showVideo ? (
                <>
                  <svg className="hicon" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="1.8" strokeLinecap="round" strokeLinejoin="round" aria-hidden="true">
                    <path d="M3 4h18v16H3zM3 17l5-5 4 4 4-6 5 6" />
                  </svg>
                  Photo
                </>
              ) : (
                <>
                  <svg className="hicon" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="1.8" strokeLinecap="round" strokeLinejoin="round" aria-hidden="true">
                    <polygon points="8,5 19,12 8,19" fill="currentColor" stroke="none" />
                  </svg>
                  Timelapse
                </>
              )}
            </button>
          )}

          {tab.alternateMesh && (
            <button
              type="button"
              className="hcompare-tool hcompare-tool-alt"
              onClick={() => setShowMesh((m) => !m)}
            >
              <svg className="hicon" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="1.8" strokeLinecap="round" strokeLinejoin="round" aria-hidden="true">
                <path d="M3 3h18v18H3zM3 9h18M3 15h18M9 3v18m6-18v18" />
              </svg>
              {showMesh ? tab.alternateMesh.backLabel : tab.alternateMesh.buttonLabel}
            </button>
          )}

          {!showVideo && (
            <button
              type="button"
              className="hcompare-tool hcompare-tool-zoom"
              aria-label="View full photo"
              onClick={() => setLightboxOpen(true)}
            >
              <svg className="hicon" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="1.8" strokeLinecap="round" strokeLinejoin="round" aria-hidden="true">
                <path d="M4 10V4h6m4 0h6v6m0 4v6h-6m-4 0H4v-6" />
              </svg>
            </button>
          )}
        </figure>

        <div className="hcompare-metrics" aria-live="polite">
          <EmpiricalChart chart={tab.chart} resVal={tab.resVal} resSub={tab.resSub}>
            <p className="hcompare-result">
              <strong>{tab.resVal}</strong> <span>{tab.resSub}</span>
            </p>
            <p className="hcompare-evidence">{evidenceWords(tab.evidence)}</p>
            {video && (
              <p className="hcompare-evidence">Timelapse: {evidenceWords(video.evidence)}</p>
            )}
          </EmpiricalChart>
        </div>
      </div>

      <dialog
        ref={dialogRef}
        className="hlightbox"
        aria-label={mediaAlt}
        onClose={() => setLightboxOpen(false)}
        onClick={(e) => {
          if (e.target === dialogRef.current) setLightboxOpen(false);
        }}
      >
        <div className="hlightbox-head">
          <h2>{mediaAlt}</h2>
          <button
            type="button"
            className="hcompare-tool"
            aria-label="Close"
            onClick={() => setLightboxOpen(false)}
          >
            <svg className="hicon" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="1.8" strokeLinecap="round" strokeLinejoin="round" aria-hidden="true">
              <path d="M6 6l12 12m0-12L6 18" />
            </svg>
          </button>
        </div>
        {/* Only once asked for, so a first visit does not fetch a second copy of the photo. */}
        {lightboxOpen && <img src={mediaSrc} alt={mediaAlt} className="hlightbox-img" />}
      </dialog>
    </div>
  );
}
