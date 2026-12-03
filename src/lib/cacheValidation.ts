import type { SkillDiscoveryResult } from "@/lib/api/skills";
const isRecord = (value: unknown): value is Record<string, unknown> =>
  typeof value === "object" && value !== null && !Array.isArray(value);
const optionalString = (value: unknown) =>
  value === undefined || typeof value === "string";
export function isSkillDiscoveryCache(
  value: unknown,
): value is SkillDiscoveryResult {
  return (
    isRecord(value) &&
    Array.isArray(value.skills) &&
    Array.isArray(value.failures) &&
    value.skills.every(
      (skill) =>
        isRecord(skill) &&
        [
          "key",
          "name",
          "description",
          "directory",
          "repoOwner",
          "repoName",
          "repoBranch",
        ].every((key) => typeof skill[key] === "string") &&
        optionalString(skill.readmeUrl),
    ) &&
    value.failures.every(
      (failure) =>
        isRecord(failure) &&
        ["owner", "name", "branch", "error"].every(
          (key) => typeof failure[key] === "string",
        ),
    )
  );
}
