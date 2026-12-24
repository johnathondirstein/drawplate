import { useRef, useState } from 'react';
import { HeroProofCompare } from '../components/hybrid/HeroProofCompare';
import { HeroVerdict } from '../components/hybrid/HeroVerdict';
import { ProofRowList } from '../components/hybrid/ProofRowList';
import { ProofStrip, RepairRow, WhyPair } from '../components/hybrid/WhyPair';
import {
  app,
  developers,
  DropZone,
  SiteFooter,
  SiteHeader,
  watch,
  type Navigation,
} from '../components/Navigation';
import { ACCURACY } from '../data/accuracy';
import type { ComparisonTabId } from '../data/empiricalProof';
import { REPO_PUBLIC } from '../lib/basics';
import './landing.css';

const PEEL_LAB = watch + '?view=peel';

export default function LandingPage({ nav }: { nav: Navigation }) {
  const fileInput = useRef<HTMLInputElement>(null);
  const open = (file: File) => nav.go(app, file);
  // A new object for every click, so the same row works twice in a row.
  const [asked, ask] = useState<{ id: ComparisonTabId }>();

  return (
    <div className="landing">
      <DropZone open={open} />
      <SiteHeader nav={nav} page="home" />

      <main className="wrap">
        <section className="hybrid-hero">
          <div className="hybrid-intro">
            <h1>Know before you print</h1>
            <p className="hybrid-lead">
              Orca slices your print. Drawplate reads every move back, finds what can ruin a four-head
              job on your <span className="nowrap">Snapmaker U1</span>, and fixes common failures in one
              press.
            </p>

            <div className="hybrid-actions">
              <button
                type="button"
                className="btn btn-primary hybrid-cta"
                onClick={() => fileInput.current?.click()}
              >
                <svg
                  className="hicon"
                  viewBox="0 0 24 24"
                  fill="none"
                  stroke="currentColor"
                  strokeWidth="1.9"
                  strokeLinecap="round"
                  strokeLinejoin="round"
                  aria-hidden="true"
                >
                  <path d="M12 15V3m-5 5 5-5 5 5M4 14v5a1 1 0 0 0 1 1h14a1 1 0 0 0 1-1v-5" />
                </svg>
                Check a file
              </button>
              <a className="btn btn-raised hybrid-cta" href={app + '?sample=tpu-spike'}>
                Try failing demo slice
              </a>

              <input
                ref={fileInput}
                type="file"
                hidden
                accept=".3mf,.stl,.gcode,.gco,.g"
                aria-label="Choose a .3mf, .stl, or .gcode.3mf print file"
                onChange={(e) => {
                  const file = e.target.files?.[0];
                  if (file) open(file);
                  e.target.value = '';
                }}
              />
            </div>

            <p className="hybrid-trust">
              <svg
                className="hicon-lock"
                viewBox="0 0 24 24"
                fill="none"
                stroke="currentColor"
                strokeWidth="1.8"
                strokeLinecap="round"
                strokeLinejoin="round"
                aria-hidden="true"
              >
                <path d="M6 10h12a1 1 0 0 1 1 1v9a1 1 0 0 1-1 1H6a1 1 0 0 1-1-1v-9a1 1 0 0 1 1-1Zm2 0V7a4 4 0 0 1 8 0v3m-4 5v2" />
              </svg>
              <span>
                Browser checks stay in your tab; optional Orca pairing runs locally on this computer.
                {REPO_PUBLIC && ' Open source under MIT or Apache 2.0.'}
              </span>
            </p>

            <WhyPair />
          </div>

          <HeroVerdict />
        </section>

        <ProofStrip />
        <RepairRow />

        <section className="hproof" aria-labelledby="hproof-title">
          <div className="hproof-words">
            <h2 id="hproof-title">Where each number comes from</h2>
            <a className="hybrid-link" href={PEEL_LAB}>
              Compare real prints
              <svg
                className="hicon"
                viewBox="0 0 24 24"
                fill="none"
                stroke="currentColor"
                strokeWidth="1.9"
                strokeLinecap="round"
                strokeLinejoin="round"
                aria-hidden="true"
              >
                <path d="M4 12h16m-7-7 7 7-7 7" />
              </svg>
            </a>
            <p className="hproof-measured">
              {ACCURACY.right} of {ACCURACY.counted} test files right. The other {ACCURACY.unsure} had no clear
              answer, so we left them out. The {ACCURACY.missed} it got wrong were good files that it failed.{' '}
              <a href={developers + '#accuracy'}>How it was measured</a>
            </p>
          </div>
          <HeroProofCompare asked={asked} />
        </section>

        <ProofRowList show={(id) => ask({ id })} />
      </main>

      <SiteFooter />
    </div>
  );
}
