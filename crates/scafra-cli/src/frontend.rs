//! `scafra new --frontend`: pages in React or Vue beside an API.

use clap::ValueEnum;
use serde_json::json;

#[derive(Clone, Copy, Debug, Eq, PartialEq, ValueEnum)]
pub(crate) enum Frontend {
    React,
    Vue,
}

/// Written by `scafra openapi client` for the template `crud`.
/// `scripts/check-frontend.sh` compares them.
const API: &str = include_str!("../templates/frontend/api.ts");
pub(crate) const README: &str = include_str!("../templates/frontend/README.md");

impl Frontend {
    pub(crate) fn files(self, package_name: &str) -> Vec<(&'static str, String)> {
        let named = |text: &str| text.replace("{{NAME}}", package_name);
        let (plugin, main) = match self {
            Self::React => ("react", "main.tsx"),
            Self::Vue => ("vue", "main.ts"),
        };
        let mut files = vec![
            ("frontend/package.json", self.package(package_name)),
            (
                "frontend/tsconfig.json",
                include_str!("../templates/frontend/tsconfig.json").to_owned(),
            ),
            (
                "frontend/vite.config.ts",
                include_str!("../templates/frontend/vite.config.ts").replace("__PLUGIN__", plugin),
            ),
            (
                "frontend/index.html",
                named(include_str!("../templates/frontend/index.html")).replace("__MAIN__", main),
            ),
            ("frontend/.gitignore", "/node_modules\n/dist\n".to_owned()),
            (
                "frontend/src/style.css",
                include_str!("../templates/frontend/style.css").to_owned(),
            ),
            ("frontend/src/api.ts", named(API)),
        ];
        files.extend(match self {
            Self::React => [
                (
                    "frontend/src/main.tsx",
                    include_str!("../templates/frontend/react/main.tsx").to_owned(),
                ),
                (
                    "frontend/src/App.tsx",
                    include_str!("../templates/frontend/react/App.tsx").to_owned(),
                ),
            ],
            Self::Vue => [
                (
                    "frontend/src/main.ts",
                    include_str!("../templates/frontend/vue/main.ts").to_owned(),
                ),
                (
                    "frontend/src/App.vue",
                    include_str!("../templates/frontend/vue/App.vue").to_owned(),
                ),
            ],
        });
        files
    }

    fn package(self, package_name: &str) -> String {
        let (check, dependencies, tools) = match self {
            Self::React => (
                "tsc",
                json!({ "react": "^19.2.0", "react-dom": "^19.2.0" }),
                json!({
                    "@types/node": "^22.0.0",
                    "@types/react": "^19.2.0",
                    "@types/react-dom": "^19.2.0",
                    "@vitejs/plugin-react": "^6.0.0",
                    "typescript": "~5.9.0",
                    "vite": "^8.0.0",
                }),
            ),
            Self::Vue => (
                "vue-tsc",
                json!({ "vue": "^3.5.0" }),
                json!({
                    "@types/node": "^22.0.0",
                    "@vitejs/plugin-vue": "^6.0.0",
                    "typescript": "~5.9.0",
                    "vite": "^8.0.0",
                    "vue-tsc": "^3.0.0",
                }),
            ),
        };
        let package = json!({
            "name": format!("{package_name}-frontend"),
            "private": true,
            "version": "0.1.0",
            "type": "module",
            "scripts": {
                "dev": "vite",
                "check": check,
                "build": format!("{check} && vite build"),
                "api": "cd .. && scafra openapi client --output frontend/src/api.ts",
            },
            "dependencies": dependencies,
            "devDependencies": tools,
        });
        format!("{package:#}\n")
    }
}
