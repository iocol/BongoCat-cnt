import { createPlugin } from '@tauri-store/pinia'
import { createPinia } from 'pinia'
import { createApp } from 'vue'

import App from './App.vue'
import { i18n } from './locales'

import 'virtual:uno.css'
import 'antdv-next/dist/reset.css'

import './assets/css/global.scss'

const pinia = createPinia()
pinia.use(createPlugin({
  saveOnChange: false,
  saveOnExit: false,
}))

createApp(App).use(pinia).use(i18n).mount('#app')
