import { Monitor, Moon, Sun } from "lucide-react";
import { useColoredMarkdown, useThemePreference, type ThemePreference } from "@/utils/theme";
import { useChatWidth, type ChatWidth } from "@/utils/chat/chatWidth";
import { useSidebarGrouping, useWorkingPlace, type SidebarGrouping, type WorkingPlace } from "@/utils/sidebarPrefs";
import { m } from "@/paraglide/messages.js";
import { setLocale, useLocale } from "@/utils/locale";
import { isLocale, type Locale } from "@/paraglide/runtime.js";
import { OptionPicker } from "@/components/chat/ModelPicker";
import { SEGMENTED_CLASS_NAME, Switch } from "@/components/ui";
import { SETTINGS_CARD_CLASS_NAME, PROJECT_DEFAULT_ROW_CLASS_NAME, SETTINGS_STACK_SECTION_CLASS_NAME } from "./settingsClassNames";

const THEME_OPTIONS: {
  value: ThemePreference;
  label: () => string;
  icon: typeof Monitor;
}[] = [
    { value: "system", label: m.settings_theme_system, icon: Monitor },
    { value: "light", label: m.settings_theme_light, icon: Sun },
    { value: "dark", label: m.settings_theme_dark, icon: Moon },
  ];

const CHAT_WIDTH_OPTIONS: { value: ChatWidth; label: () => string }[] = [
  { value: "balanced", label: m.settings_chat_width_balanced },
  { value: "wide", label: m.settings_chat_width_wide },
  { value: "full", label: m.settings_chat_width_full },
];

const LOCALE_CHOICES: { id: Locale; label: string }[] = [
  { id: "en", label: "English" },
  { id: "zh-CN", label: "简体中文" },
  { id: "fa", label: "فارسی" },
  { id: "ar", label: "العربية" },
  { id: "es", label: "Español" },
  { id: "hi", label: "हिन्दी" },
  { id: "ko", label: "한국어" },
  { id: "ja", label: "日本語" },
  { id: "pl", label: "Polski" },
  { id: "ru", label: "Русский" },
  { id: "tr", label: "Türkçe" },
  { id: "vi", label: "Tiếng Việt" },
  { id: "te", label: "తెలుగు" },
];

export function AppearanceTab() {
  const locale = useLocale();
  const [preference, setPreference] = useThemePreference();
  const [coloredMarkdown, setColoredMarkdown] = useColoredMarkdown();
  const [chatWidth, setChatWidth] = useChatWidth();
  const [sidebarGrouping, setSidebarGrouping] = useSidebarGrouping();
  const [workingPlace, setWorkingPlace] = useWorkingPlace();

  const onKeyDown = (e: React.KeyboardEvent) => {
    const dir =
      e.key === "ArrowRight" || e.key === "ArrowDown"
        ? 1
        : e.key === "ArrowLeft" || e.key === "ArrowUp"
          ? -1
          : 0;
    if (!dir) return;
    e.preventDefault();
    const radios = [
      ...e.currentTarget.querySelectorAll<HTMLButtonElement>('[role="radio"]'),
    ];
    const from = radios.findIndex((r) => r === document.activeElement);
    const anchor =
      from === -1 ? THEME_OPTIONS.findIndex((o) => o.value === preference) : from;
    const next = (anchor + dir + THEME_OPTIONS.length) % THEME_OPTIONS.length;
    setPreference(THEME_OPTIONS[next].value);
    radios[next]?.focus();
  };

  const groupingOptions: { value: SidebarGrouping; label: () => string }[] = [
    { value: "inbox", label: m.sidebar_one_list },
    { value: "projects", label: m.projects_home_projects },
  ];
  const workingPlaceOptions: { value: WorkingPlace; label: () => string }[] = [
    { value: "above", label: m.sidebar_working_above },
    { value: "below", label: m.sidebar_working_below },
    { value: "bottom", label: m.sidebar_working_bottom },
  ];

  return (
    <div className="settings-stack">
      <section className={SETTINGS_STACK_SECTION_CLASS_NAME}>
        <h2>{m.settings_appearance_heading()}</h2>
        <div className={`${SETTINGS_CARD_CLASS_NAME} mt-3`}>
          <div className={`${PROJECT_DEFAULT_ROW_CLASS_NAME} flex-wrap gap-y-2`}>
            <div className="project-default-title text-base font-medium">{m.settings_theme_heading()}</div>
            <div
              className={`${SEGMENTED_CLASS_NAME} theme-segmented flex-none`}
              role="radiogroup"
              aria-label={m.settings_theme_heading()}
              onKeyDown={onKeyDown}
            >
              {THEME_OPTIONS.map(({ value, label, icon: Icon }) => (
                <button
                  key={value}
                  type="button"
                  role="radio"
                  aria-checked={preference === value}
                  tabIndex={preference === value ? 0 : -1}
                  className={`theme-segment ${preference === value ? "active" : ""}`}
                  onClick={() => setPreference(value)}
                >
                  <Icon size={14} />
                  {label()}
                </button>
              ))}
            </div>
          </div>
          <div className={`${PROJECT_DEFAULT_ROW_CLASS_NAME} flex-wrap gap-y-2`}>
            <div>
              <div className="project-default-title text-base font-medium">{m.settings_chat_width_heading()}</div>
              <p>{m.settings_chat_width_description()}</p>
            </div>
            <div
              className={`${SEGMENTED_CLASS_NAME} flex-none`}
              role="group"
              aria-label={m.settings_chat_width_heading()}
            >
              {CHAT_WIDTH_OPTIONS.map(({ value, label }) => (
                <button
                  key={value}
                  type="button"
                  aria-pressed={chatWidth === value}
                  className={chatWidth === value ? "active" : ""}
                  onClick={() => setChatWidth(value)}
                >
                  {label()}
                </button>
              ))}
            </div>
          </div>
          <div className={PROJECT_DEFAULT_ROW_CLASS_NAME}>
            <div>
              <div className="project-default-title text-base font-medium">{m.settings_colored_markdown_heading()}</div>
              <p>{m.settings_colored_markdown_description()}</p>
            </div>
            <Switch
              type="button"
              checked={coloredMarkdown}
              aria-label={m.settings_colored_markdown_heading()}
              onClick={() => setColoredMarkdown(!coloredMarkdown)}
            />
          </div>
          <div className={PROJECT_DEFAULT_ROW_CLASS_NAME}>
            <div className="project-default-title text-base font-medium">{m.settings_language_heading()}</div>
            <div className="w-52 flex-none">
              <OptionPicker
                choices={LOCALE_CHOICES}
                value={locale}
                variant="field"
                dropDown
                onSelect={(next) => {
                  if (isLocale(next)) setLocale(next);
                }}
              />
            </div>
          </div>
        </div>
      </section>
      <section className={SETTINGS_STACK_SECTION_CLASS_NAME}>
        <h2>{m.settings_sidebar_heading()}</h2>
        <div className={`${SETTINGS_CARD_CLASS_NAME} mt-3`}>
          <div className={`${PROJECT_DEFAULT_ROW_CLASS_NAME} flex-wrap gap-y-2`}>
            <div>
              <div className="project-default-title text-base font-medium">{m.sidebar_group_by()}</div>
              <p>{m.settings_sidebar_grouping_description()}</p>
            </div>
            <div
              className={`${SEGMENTED_CLASS_NAME} flex-none`}
              role="group"
              aria-label={m.sidebar_group_by()}
            >
              {groupingOptions.map(({ value, label }) => (
                <button
                  key={value}
                  type="button"
                  aria-pressed={sidebarGrouping === value}
                  className={sidebarGrouping === value ? "active" : ""}
                  onClick={() => setSidebarGrouping(value)}
                >
                  {label()}
                </button>
              ))}
            </div>
          </div>
          {sidebarGrouping === "inbox" && (
            <div className={`${PROJECT_DEFAULT_ROW_CLASS_NAME} flex-wrap gap-y-2`}>
              <div>
                <div className="project-default-title text-base font-medium">{m.sidebar_working_section()}</div>
                <p>{m.settings_sidebar_working_description()}</p>
              </div>
              <div
                className={`${SEGMENTED_CLASS_NAME} flex-none`}
                role="group"
                aria-label={m.sidebar_working_section()}
              >
                {workingPlaceOptions.map(({ value, label }) => (
                  <button
                    key={value}
                    type="button"
                    aria-pressed={workingPlace === value}
                    className={workingPlace === value ? "active" : ""}
                    onClick={() => setWorkingPlace(value)}
                  >
                    {label()}
                  </button>
                ))}
              </div>
            </div>
          )}
        </div>
      </section>
    </div>
  );
}
