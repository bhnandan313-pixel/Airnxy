import React from 'react';
import ReactDOM from 'react-dom/client';
import '../styles/index.css';
import { HudApp } from './HudApp';

ReactDOM.createRoot(document.getElementById('root') as HTMLElement).render(
  <React.StrictMode>
    <HudApp />
  </React.StrictMode>,
);
