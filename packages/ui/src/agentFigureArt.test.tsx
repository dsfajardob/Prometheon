import { cleanup, render, screen } from '@testing-library/react';
import { afterEach, describe, expect, it } from 'vitest';
import { AgentFigureArt, serializeAgentFigureSvg } from './index';

afterEach(() => {
  cleanup();
});

const HEX_COLOR_RE = /#[0-9a-fA-F]{3,8}/;

describe('AgentFigureArt & serializeAgentFigureSvg', () => {
  it('renders deterministically for identical name and runtimeKind', () => {
    const first = render(
      <AgentFigureArt
        name="Architect"
        runtimeKind="cli_harness"
        size={120}
        className="custom-frame"
      />,
    );
    const firstSvg = screen.getByTestId('agent-figure-art');
    expect(firstSvg.tagName.toLowerCase()).toBe('svg');
    expect(firstSvg.getAttribute('width')).toBe('120');
    expect(firstSvg.getAttribute('height')).toBe('120');
    expect(firstSvg.getAttribute('data-runtime-kind')).toBe('cli_harness');
    expect(firstSvg.getAttribute('aria-label')).toBe('Architect figure');
    const firstMarkup = firstSvg.innerHTML;
    first.unmount();

    const second = render(
      <AgentFigureArt name="Architect" runtimeKind="cli_harness" size={120} />,
    );
    const secondSvg = screen.getByTestId('agent-figure-art');
    expect(secondSvg.innerHTML).toBe(firstMarkup);
    second.unmount();

    const defaultKind = render(<AgentFigureArt name="Architect" size={120} />);
    expect(screen.getByTestId('agent-figure-art').innerHTML).toBe(firstMarkup);
    defaultKind.unmount();
  });

  it('produces distinct geometric motifs across names and runtimeKinds', () => {
    const cliArchitect = serializeAgentFigureSvg({
      name: 'Architect',
      runtimeKind: 'cli_harness',
    });
    const cliVerifier = serializeAgentFigureSvg({
      name: 'Verifier',
      runtimeKind: 'cli_harness',
    });
    const customArchitect = serializeAgentFigureSvg({
      name: 'Architect',
      runtimeKind: 'custom_program',
    });
    const assetArchitect = serializeAgentFigureSvg({
      name: 'Architect',
      runtimeKind: 'asset_worker',
    });
    const unknownArchitect = serializeAgentFigureSvg({
      name: 'Architect',
      runtimeKind: 'wasm_sandbox',
    });

    const variants = new Set([
      cliArchitect,
      cliVerifier,
      customArchitect,
      assetArchitect,
      unknownArchitect,
    ]);
    expect(variants.size).toBe(5);
  });

  it('serializes valid standalone SVG XML with semantic OKLCH token refs and zero hex literals', () => {
    const svgString = serializeAgentFigureSvg({
      name: 'Build & <Test> "Agent"',
      runtimeKind: 'custom_program',
      size: 128,
    });

    expect(svgString.startsWith('<svg xmlns="http://www.w3.org/2000/svg"')).toBe(
      true,
    );
    expect(svgString.endsWith('</svg>')).toBe(true);
    expect(HEX_COLOR_RE.test(svgString)).toBe(false);
    expect(svgString).toContain('var(--card)');
    expect(svgString).toContain('var(--border)');
    expect(svgString).toContain('width="128"');
    expect(svgString).toContain('height="128"');

    const parsed = new DOMParser().parseFromString(svgString, 'image/svg+xml');
    expect(parsed.querySelector('parsererror')).toBeNull();
    const root = parsed.documentElement;
    expect(root.tagName.toLowerCase()).toBe('svg');
    expect(root.getAttribute('aria-label')).toBe(
      'Build & <Test> "Agent" figure',
    );
    expect(root.children.length).toBeGreaterThanOrEqual(6);
  });

  it('supports custom testId and clamps invalid sizes safely', () => {
    render(
      <AgentFigureArt
        name=""
        runtimeKind="asset_worker"
        size={-10}
        testId="custom-figure"
      />,
    );
    const svg = screen.getByTestId('custom-figure');
    expect(svg.getAttribute('aria-label')).toBe('Agent figure');
    expect(svg.getAttribute('width')).toBe('96');
    expect(svg.getAttribute('height')).toBe('96');
  });
});
