
## The pages

`frontend` has the pages, in TypeScript. They need Node 22 or later:

```bash
cd frontend
npm install
npm run dev
```

Open <http://localhost:5173> while `scafra dev` runs. Calls to `/api` go to the
application.

`frontend/src/api.ts` has the types and the calls. After a change in the routes,
`npm run api` writes it again, and `npm run check` shows what no longer fits.

`npm run build` writes the pages to `frontend/dist`. Serve them from the same
address as the application, with `/api` in front of its routes, and choose a way
to sign in, such as `scafra add oidc`.
