import { createApp } from 'vue'
import { createPinia } from 'pinia'
import naive from 'naive-ui'
import './style.css'
import App from './App.vue'
import router from './router'

const app = createApp(App).use(createPinia()).use(naive)
app.use(router)
router.isReady().then(() => app.mount('#app'))
