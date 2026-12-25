/** What the command line tools tell an assistant about `plate` has to match what the program does. */
import assert from 'node:assert/strict';
import { test } from 'node:test';
import { CLI_TOOL_LIST } from '../cli-tools.mjs';

test('tools that answer about one plate say the plate number is required for several plates', () => {
  const taking = CLI_TOOL_LIST.filter((tool) => tool.inputSchema.properties.plate);
  assert.deepEqual(
    taking.map((tool) => tool.name),
    ['drawplate_surface_promise', 'drawplate_swap_bill', 'drawplate_fit_check', 'drawplate_my_u1_fit', 'drawplate_shrink', 'drawplate_finish_part'],
  );
  for (const tool of taking) assert.match(tool.inputSchema.properties.plate.description, /Required when the archive holds more than one plate/, tool.name);
});
