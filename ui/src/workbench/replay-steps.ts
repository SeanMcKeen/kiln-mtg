/** Recorded Step debug names emitted by the engine's capture cursor. The
 * protocol remains an exact string filter for compatibility with saved logs. */
export const replaySteps=[
  ['setup','Setup'],['Untap','Untap'],['Upkeep','Upkeep'],['Draw','Draw'],
  ['PrecombatMain','Precombat main'],['BeginCombat','Begin combat'],
  ['DeclareAttackers','Declare attackers'],['DeclareBlockers','Declare blockers'],
  ['FirstStrikeDamage','First-strike damage'],['CombatDamage','Combat damage'],
  ['EndCombat','End combat'],['PostcombatMain','Postcombat main'],['End','End step'],['Cleanup','Cleanup']
] as const;
