import JsonEditor from "@/components/JsonEditor";
import React, { useEffect, useState } from "react";
import { useTranslation } from "react-i18next";
interface AgyEnvSectionProps {
  value: string;
  onChange: (value: string) => void;
  onBlur?: () => void;
  error?: string;
}
/**
 * AgyEnvSection - .env editor section for Agy environment variables
 */
export const AgyEnvSection: React.FC<AgyEnvSectionProps> = ({
  value,
  onChange,
  onBlur,
  error,
}) => {
  const { t } = useTranslation();
  const [isDarkMode, setIsDarkMode] = useState(false);
  useEffect(() => {
    setIsDarkMode(document.documentElement.classList.contains("dark"));
    const observer = new MutationObserver(() => {
      setIsDarkMode(document.documentElement.classList.contains("dark"));
    });
    observer.observe(document.documentElement, {
      attributes: true,
      attributeFilter: ["class"],
    });
    return () => observer.disconnect();
  }, []);
  const handleChange = (newValue: string) => {
    onChange(newValue);
    if (onBlur) {
      onBlur();
    }
  };
  return (
    <div className="space-y-2">
      <label htmlFor="agyEnv" className="block text-sm font-medium text-fg-1">
        {t("provider.form.agy.envFile")}
      </label>

      <JsonEditor
        ariaLabel="Antigravity .env"
        value={value}
        onChange={handleChange}
        placeholder={`GOOGLE_GEMINI_BASE_URL=https://your-api-endpoint.com/
GEMINI_API_KEY=sk-your-api-key-here
GEMINI_MODEL=gemini-3.6-flash`}
        darkMode={isDarkMode}
        rows={3}
        showValidation={false}
        language="javascript"
      />

      {error && <p className="text-xs text-danger-text">{error}</p>}

      {!error && (
        <p className="text-xs text-fg-2">
          {t("provider.form.agy.envFileHint")}
        </p>
      )}
    </div>
  );
};
interface AgyConfigSectionProps {
  value: string;
  onChange: (value: string) => void;
  configError?: string;
}
/**
 * AgyConfigSection - settings.json editor section
 */
export const AgyConfigSection: React.FC<AgyConfigSectionProps> = ({
  value,
  onChange,
  configError,
}) => {
  const { t } = useTranslation();
  const [isDarkMode, setIsDarkMode] = useState(false);
  useEffect(() => {
    setIsDarkMode(document.documentElement.classList.contains("dark"));
    const observer = new MutationObserver(() => {
      setIsDarkMode(document.documentElement.classList.contains("dark"));
    });
    observer.observe(document.documentElement, {
      attributes: true,
      attributeFilter: ["class"],
    });
    return () => observer.disconnect();
  }, []);
  return (
    <div className="space-y-2">
      <label
        htmlFor="agyConfig"
        className="block text-sm font-medium text-fg-1"
      >
        {t("provider.form.agy.configJson")}
      </label>

      <JsonEditor
        ariaLabel="Antigravity settings.json"
        value={value}
        onChange={onChange}
        placeholder={'{"model":{"name":"gemini-3.8-flash"}}'}
        darkMode={isDarkMode}
        rows={3}
        showValidation={true}
        language="json"
      />

      {configError && <p className="text-xs text-danger-text">{configError}</p>}

      {!configError && (
        <p className="text-xs text-fg-2">
          {t("provider.form.agy.configJsonHint")}
        </p>
      )}
    </div>
  );
};
