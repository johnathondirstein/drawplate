import { Fragment, useRef, useState } from 'react';
import { Answer } from '../components/landing/Answer';
import { Measured } from '../components/landing/Measured';
import { Copy } from '../components/Copy';
import { app, base, DropZone, RepoLink, SiteFooter, SiteHeader, type Navigation } from '../components/Navigation';
import { SWAPS } from '../data/measured';
import { detectPairSystem, PAIR_COMMANDS, REPO_PUBLIC, type PairSystem } from '../lib/basics';
import { later } from '../lib/later';
import './landing.css';

/** Fetched on its own, so the words and the button never wait for the 3D plate. Its place is kept. */
const PLACE = <div className="plate"><div className="plate-view" /><div className="plate-bar" /></div>;
const HeroPlate = later(() => import('../components/landing/HeroPlate').then((m) => m.HeroPlate), () => PLACE);

export default function LandingPage({ nav }: { nav: Navigation }) {
  const fileInput = useRef<HTMLInputElement>(null);
  const [pairOs, setPairOs] = useState<PairSystem>(() => detectPairSystem());
  const pair = PAIR_COMMANDS.find((item) => item.id === pairOs) ?? PAIR_COMMANDS[0];
  const open = (file: File) => nav.go(app, file);

  return (
    <div className="landing">
      <DropZone open={open} />
      <SiteHeader nav={nav} page="home" />

      <main>
        <section className="hero">
          <div className="hero-words">
            <h1>Find the bad move before your printer makes it</h1>
            <p>
              Drawplate checks your sliced <span className="nowrap">Snapmaker U1</span> file, right in your browser.
            </p>
            <div className="hero-actions">
              <button type="button" className="btn btn-primary btn-large" onClick={() => fileInput.current?.click()}>
                Check a file
              </button>
              <a className="btn btn-raised btn-large" href={app + '?sample=tpu-spike'}>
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
          </div>
          <HeroPlate slate={nav.slate} waiting={PLACE} />
        </section>

        <Answer />

        <section className="wrap band" aria-labelledby="swaps-title">
          <figure>
            <img
              className="band-specks"
              src={base + 'media/fail-phantom-orange.webp'}
              alt="Small orange specks of PETG printed on charcoal parts"
              width={1200}
              height={1600}
              loading="lazy"
              decoding="async"
            />
          </figure>
          <div>
            <h2 id="swaps-title">
              {SWAPS.beforeSwaps} head swaps where {SWAPS.afterSwaps} would do
            </h2>
            <p>
              That was one whole project. On one plate, the orange head had almost nothing to print and left these
              specks. Drawplate names that head.
            </p>
          </div>
        </section>

        <section className="wrap band band-flip" aria-labelledby="under-title">
          <figure>
            <img
              src={base + 'media/peel-real-ab-underside.jpg'}
              alt="The undersides of two printed bridges, side by side. The left one is covered in small pits. The right one is even."
              loading="lazy"
              decoding="async"
            />
            <figcaption>
              <span>PLA supports</span>
              <span>PETG release layer</span>
            </figcaption>
          </figure>
          <div>
            <h2 id="under-title">Supports that let go</h2>
            <p>Not sliced yet? Drawplate can add a thin release layer from a spare head.</p>
            <a className="page-link" href={app + '?sample=peel-test'}>
              Try the support demo
            </a>
          </div>
        </section>

        <section className="wrap orca" id="orca" aria-labelledby="orca-title">
          <h2 id="orca-title">Check slices as you export from Orca</h2>
          <p>A website cannot reach Orca, so install the helper once.</p>
          <p className="orca-phone">Open this page on your computer to set it up.</p>
          <ol>
            <li>
              <h3>Close Orca, then paste in {pair.shell}</h3>
              <div className="seg orca-os" role="group" aria-label="Operating system">
                {PAIR_COMMANDS.map((item) => (
                  <button
                    key={item.id}
                    type="button"
                    aria-pressed={item.id === pair.id}
                    onClick={() => setPairOs(item.id)}
                  >
                    {item.label}
                  </button>
                ))}
              </div>
              <div className="orca-command">
                {/* A long address may break after a slash, and nowhere else. */}
                <code>
                  {pair.command.split(/(?<=\w\/)/).map((part, i) => (
                    <Fragment key={i}>
                      {part}
                      <wbr />
                    </Fragment>
                  ))}
                </code>
                <Copy label="Copy command" value={pair.command} />
              </div>
              <p>{pair.note}</p>
              {REPO_PUBLIC && (
                <RepoLink path="/releases" className="page-link">
                  All downloads
                </RepoLink>
              )}
            </li>
            <li>
              <h3>Pick a Drawplate Safe preset and export</h3>
              <p>Sending straight to the printer skips the check.</p>
            </li>
          </ol>
        </section>

        <Measured />
      </main>

      <SiteFooter />
    </div>
  );
}
